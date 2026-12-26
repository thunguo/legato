//! M2.2 `DiscussionRoomEngine`: Shared Room Bus + Claims Board + Dual-Speed Conflict Gating (D6)
//! + Deterministic Floor Controller + Stealth Host (D5) + Anti-Ping-Pong Guardrails + <500ms Human Preempt.
//!
//! Strictly lives in `L1 execution/` — depends ONLY on `L0 infra`, `legato-db`, `legato-protocol`.

use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::sync::Arc;

use legato_protocol::{
    AgentSelection, BindingScopeKind, ClaimEntry, ClaimStatus, ClaimsBoard, DecisionPacket,
    DiscussionAddParticipantParams, DiscussionConvergeParams, DiscussionDecideTradeoffParams,
    DiscussionDetailResult, DiscussionInterjectParams, DiscussionRoom, DiscussionRoomStatus,
    ErrorCode, IsolationMode, OpenTradeoff, PermissionMode, PushEvent, RoomMessage,
    RoomReactionKind, RoomSenderKind, RpcError, Run, RunNode, TradeoffOption,
};
use serde::Deserialize;
use tokio::sync::{Mutex, mpsc, watch};

use super::RunEngine;
use crate::execution::context_spine::{ContextSpineInput, prepare_agent_context};
use crate::execution::isolation::SnapshotManifest;
use crate::execution::ledger::{commit_decision_packet_to_ledger, extract_file_line_anchors};
use crate::execution::routing::{current_slot_for_run, format_slot_label};
use crate::execution::types::{AdapterRunRequest, BridgeAttentionContext};
use crate::infra::orchestration_store::execution_slot_key;

const DEFAULT_MAX_EFFECTIVE_TURNS: u32 = 8;
const MAX_PING_PONG_ROUNDS_PER_CLAIM: u32 = 2;

#[derive(Debug)]
pub(super) enum RoomControlCmd {
    /// Human interjection already persisted to `room_messages` by `interject_discussion`.
    HumanPreempted,
    ForceConverge,
    ExtendRounds(u32),
    AddParticipant(AgentSelection),
}

#[derive(Debug, Clone)]
pub(super) struct ActiveRoomHandle {
    pub cmd_tx: mpsc::UnboundedSender<RoomControlCmd>,
    pub floor_cancel_tx: Arc<Mutex<watch::Sender<bool>>>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct ConflictGateVote {
    #[serde(default = "default_pass_action")]
    pub action: String,
    #[serde(default = "default_urgency")]
    pub urgency: u8,
    #[serde(default = "default_conflict_type")]
    pub conflict_type: String,
    #[serde(default)]
    pub summary: String,
}

fn default_pass_action() -> String {
    "pass".to_owned()
}
fn default_urgency() -> u8 {
    1
}
fn default_conflict_type() -> String {
    "edge_case".to_owned()
}

impl ConflictGateVote {
    #[must_use]
    pub fn is_interject(&self) -> bool {
        self.action.trim().eq_ignore_ascii_case("interject")
    }

    /// Deterministic Floor Controller score: `code_fact > architecture > edge_case`, tie-break by urgency.
    #[must_use]
    pub fn floor_priority(&self) -> u32 {
        let type_weight = match self.conflict_type.trim().to_ascii_lowercase().as_str() {
            "code_fact" => 300,
            "architecture" => 200,
            _ => 100,
        };
        type_weight + u32::from(self.urgency.clamp(1, 3)) * 20
    }
}

#[derive(Debug, Clone, Deserialize)]
struct StancePayload {
    #[serde(default)]
    position: String,
    #[serde(default)]
    key_concern: String,
    #[serde(default)]
    evidence_refs: Vec<String>,
}

#[derive(Debug, Clone, Deserialize)]
struct PacketJson {
    #[serde(default)]
    summary_md: String,
    #[serde(default)]
    consensus: Vec<String>,
    #[serde(default)]
    rejected_pitfalls: Vec<String>,
    #[serde(default)]
    evidence_anchors: Vec<String>,
    #[serde(default)]
    recommended_next_action: String,
}

impl RunEngine {
    /// Execute a real shared-bus, conflict-driven Discussion Room (`RunShape::Discuss`).
    pub(super) async fn execute_discussion_room(
        self: &Arc<Self>,
        run: &Run,
        nodes: &[RunNode],
        ctx: &super::RunExecutionContext,
        _pre_snapshot: Option<&SnapshotManifest>,
    ) -> Result<String, RpcError> {
        // Deduplicate participants while preserving order; stealth moderator defaults to current
        // thread's primary Harness (D5).
        let tid_last = run.thread_id.clone();
        let last_main_agent = self
            .store
            .run_read(move |s| s.last_assistant_agent(&tid_last))
            .await
            .ok()
            .flatten();

        let mut participants: Vec<String> = Vec::new();
        for n in nodes {
            if n.node_key == "synthesis" {
                continue;
            }
            if let Some(aid) = n.agent_id.as_deref()
                && !participants.iter().any(|p| p == aid)
            {
                participants.push(aid.to_owned());
            }
        }
        if participants.is_empty() {
            participants.push(
                run.primary_agent_id
                    .clone()
                    .unwrap_or_else(|| "claude".to_owned()),
            );
        }
        let moderator_agent_id = last_main_agent
            .filter(|a| participants.contains(a))
            .or_else(|| run.primary_agent_id.clone())
            .unwrap_or_else(|| participants[0].clone());
        if !participants.contains(&moderator_agent_id) {
            participants.insert(0, moderator_agent_id.clone());
        }

        // Check if this discussion was attached to an existing Compare run or Patch (G2 / G4).
        let source_patch_id = ctx
            .references
            .iter()
            .find(|r| r.kind == legato_protocol::ReferenceKind::Patch)
            .map(|r| r.id.clone());
        let parked_compare_run_id = if let Some(ref pid) = source_patch_id {
            let pid_c = pid.clone();
            self.store
                .run_read(move |s| s.get_patch(&pid_c).map(|p| p.run_id))
                .await
                .ok()
        } else {
            None
        };

        // G2: Park Compare worktree leases in `parked_in_discuss` so they stay alive for post-discuss Fusion!
        if let Some(ref cmp_rid) = parked_compare_run_id {
            let rid_c = cmp_rid.clone();
            if let Ok(parked) = self
                .store
                .run_write(move |s| {
                    let leases = s.list_worktree_leases_for_run(&rid_c)?;
                    let mut out = Vec::new();
                    for l in leases {
                        if l.status == legato_protocol::WorktreeLeaseStatus::AwaitingDecision {
                            out.push(s.update_worktree_lease_status(
                                &l.id,
                                legato_protocol::WorktreeLeaseStatus::ParkedInDiscuss,
                            )?);
                        }
                    }
                    Ok(out)
                })
                .await
            {
                for l in parked {
                    self.emit(PushEvent::WorktreeLeaseUpdated(l));
                }
            }
        }

        // Create persisted `discussion_rooms` record.
        let tid_room = run.thread_id.clone();
        let rid_room = run.id.clone();
        let mod_room = moderator_agent_id.clone();
        let parts_room = participants.clone();
        let topic_room = run.prompt.clone();
        let sp_room = source_patch_id.clone();
        let pc_room = parked_compare_run_id.clone();
        let mut room = self
            .store
            .run_write(move |s| {
                s.create_discussion_room(
                    &tid_room,
                    &rid_room,
                    &mod_room,
                    &parts_room,
                    &topic_room,
                    sp_room.as_deref(),
                    pc_room.as_deref(),
                )
            })
            .await
            .map_err(RpcError::from)?;
        self.emit(PushEvent::DiscussionUpdated(room.clone()));

        // Register real-time control handle for <500ms human preempt & room controls.
        let (cmd_tx, mut cmd_rx) = mpsc::unbounded_channel::<RoomControlCmd>();
        let (initial_floor_tx, _) = watch::channel(false);
        let floor_cancel_tx = Arc::new(Mutex::new(initial_floor_tx));
        self.active_rooms.lock().await.insert(
            room.id.clone(),
            ActiveRoomHandle {
                cmd_tx,
                floor_cancel_tx: Arc::clone(&floor_cancel_tx),
            },
        );

        let result = self
            .drive_discussion_loop(
                run,
                nodes,
                ctx,
                &mut room,
                &mut cmd_rx,
                &floor_cancel_tx,
                DEFAULT_MAX_EFFECTIVE_TURNS,
            )
            .await;

        self.active_rooms.lock().await.remove(&room.id);
        result
    }

    #[allow(clippy::too_many_arguments)]
    async fn drive_discussion_loop(
        self: &Arc<Self>,
        run: &Run,
        nodes: &[RunNode],
        ctx: &super::RunExecutionContext,
        room: &mut DiscussionRoom,
        cmd_rx: &mut mpsc::UnboundedReceiver<RoomControlCmd>,
        floor_cancel_tx: &Arc<Mutex<watch::Sender<bool>>>,
        initial_budget: u32,
    ) -> Result<String, RpcError> {
        let mut claims_board = room.claims_board.clone();
        let mut last_seen_seq: HashMap<String, i64> = HashMap::new();
        let mut round_budget = initial_budget;
        let mut effective_turns: u32 = 0;
        let mut force_converge = false;
        let mut open_tradeoffs: Vec<OpenTradeoff> = Vec::new();
        let mut total_gate_tokens_saved_note = 0u32;

        // G4: Build grounded evidence dossier (including ALL candidate patches on Compare -> Discuss!).
        let mut dossier = format!("Topic: {}\n", room.topic);
        let mut included_patch_ids: HashSet<String> = HashSet::new();
        if let Some(ref pid) = room.source_patch_id {
            let pid_c = pid.clone();
            if let Ok((patch, diff_text)) = self
                .store
                .run_read(move |s| {
                    let p = s.get_patch(&pid_c)?;
                    let bytes = s.get_blob(&p.diff_blob_hash)?;
                    Ok((p, String::from_utf8_lossy(&bytes).into_owned()))
                })
                .await
            {
                included_patch_ids.insert(patch.id.clone());
                let clipped: String = diff_text.chars().take(4000).collect();
                dossier.push_str(&format!(
                    "\n## Grounded Code Patch `{}` ({})\n```diff\n{clipped}\n```\n",
                    patch.title, patch.id
                ));
            }
        }
        if let Some(ref cmp_rid) = room.parked_compare_run_id {
            let rid_c = cmp_rid.clone();
            if let Ok((leases, candidate_patches)) = self
                .store
                .run_read(move |s| {
                    let leases = s.list_worktree_leases_for_run(&rid_c)?;
                    let patches = s.list_patches_for_run(&rid_c)?;
                    let mut enriched = Vec::new();
                    for p in patches {
                        let diff = s
                            .get_blob(&p.diff_blob_hash)
                            .map(|b| String::from_utf8_lossy(&b).into_owned())
                            .unwrap_or_default();
                        enriched.push((p, diff));
                    }
                    Ok((leases, enriched))
                })
                .await
            {
                if !leases.is_empty() {
                    dossier.push_str("\n## Parked Candidate Worktrees (Read-Only)\n");
                    for l in leases {
                        dossier.push_str(&format!(
                            "- `{}` (verify={:?}, path=`{}`)\n",
                            l.id, l.verify_status, l.worktree_path
                        ));
                    }
                }
                for (patch, diff_text) in candidate_patches {
                    if !included_patch_ids.insert(patch.id.clone()) || diff_text.trim().is_empty() {
                        continue;
                    }
                    let clipped: String = diff_text.chars().take(2500).collect();
                    dossier.push_str(&format!(
                        "\n## Candidate Patch `{}` ({})\n```diff\n{clipped}\n```\n",
                        patch.title, patch.id
                    ));
                }
            }
        }

        // 1. Stealth Host Opening (no chatter, straight to topic + review focus).
        let opening_msg = self
            .append_and_emit_room_msg(
                &room.id,
                RoomSenderKind::Moderator,
                Some(&room.moderator_agent_id),
                None,
                &[],
                RoomReactionKind::Open,
                &format!(
                    "聚焦议题：{}。请各方基于仓库真实代码提出实质分歧或代码事实依据，无实质异议请直接返回 pass。",
                    room.topic.chars().take(200).collect::<String>()
                ),
            )
            .await?;

        // 2. Anti-Anchoring Cold-Start: private independent stance snapshots (parallel, hidden from siblings).
        let mut stance_handles = Vec::new();
        for agent_id in &room.participants {
            let engine = Arc::clone(self);
            let run_c = run.clone();
            let room_id = room.id.clone();
            let aid = agent_id.clone();
            let dossier_c = dossier.clone();
            let cwd = ctx.cwd.clone();
            let cancel_rx = ctx.cancel_rx.clone();
            let node_id = nodes
                .iter()
                .find(|n| n.agent_id.as_deref() == Some(aid.as_str()))
                .map(|n| n.id.clone())
                .unwrap_or_else(|| nodes.first().map(|n| n.id.clone()).unwrap_or_default());
            stance_handles.push(tokio::spawn(async move {
                let prompt = format!(
                    "Independent cold-start stance (other participants' opinions are intentionally hidden to avoid anchoring).\n\
                     Inspect real files in the workspace if needed, then return concise JSON:\n\
                     {{\"position\":\"your crisp stance\",\"key_concern\":\"main technical risk or trade-off\",\"evidence_refs\":[\"path/to/file:line\"]}}\n\n{dossier_c}"
                );
                let text = engine
                    .run_room_agent_call(
                        &run_c,
                        &node_id,
                        &room_id,
                        &aid,
                        &cwd,
                        "DiscussionStance",
                        &prompt,
                        Some("low"),
                        cancel_rx,
                    )
                    .await
                    .map_err(|err| (aid.clone(), err))?;
                Ok::<_, (String, RpcError)>((aid, text))
            }));
        }

        let mut cold_start_failures: Vec<(String, String)> = Vec::new();
        for handle in stance_handles {
            if *ctx.cancel_rx.borrow() {
                break;
            }
            match handle.await {
                Ok(Ok((aid, raw))) => {
                    let parsed = parse_json_loose::<StancePayload>(&raw);
                    let (pos, concern, refs) = match parsed {
                        Some(st) => (st.position, st.key_concern, st.evidence_refs),
                        None => (
                            raw.lines().next().unwrap_or("").chars().take(160).collect(),
                            String::new(),
                            Vec::new(),
                        ),
                    };
                    let verified_refs = filter_verified_anchors(&refs, &raw, &ctx.cwd);
                    if !pos.trim().is_empty() {
                        claims_board.entries.push(ClaimEntry {
                            id: format!("claim_{}", claims_board.entries.len() + 1),
                            text: if concern.trim().is_empty() {
                                pos.trim().to_owned()
                            } else {
                                format!("{} (concern: {})", pos.trim(), concern.trim())
                            },
                            status: ClaimStatus::ActiveDispute,
                            proponent_agent_id: Some(aid.clone()),
                            evidence_refs: verified_refs.clone(),
                            round_count: 1,
                        });
                    }
                    let _ = self
                        .append_and_emit_room_msg(
                            &room.id,
                            if aid == room.moderator_agent_id {
                                RoomSenderKind::Moderator
                            } else {
                                RoomSenderKind::Participant
                            },
                            Some(&aid),
                            Some(&opening_msg.id),
                            &verified_refs,
                            RoomReactionKind::Evidence,
                            &format_stance_message(&pos, &concern),
                        )
                        .await;
                }
                Ok(Err((aid, err))) => {
                    cold_start_failures.push((aid.clone(), err.detail.clone()));
                    let _ = self
                        .append_and_emit_room_msg(
                            &room.id,
                            RoomSenderKind::Participant,
                            Some(&aid),
                            Some(&opening_msg.id),
                            &[],
                            RoomReactionKind::Evidence,
                            &format!("执行者 `{aid}` 初判失败：{}", err.detail),
                        )
                        .await;
                }
                Err(join_err) => {
                    cold_start_failures.push(("participant".to_owned(), join_err.to_string()));
                }
            }
        }
        if !cold_start_failures.is_empty() && cold_start_failures.len() >= room.participants.len() {
            let detail = cold_start_failures
                .iter()
                .map(|(a, e)| format!("{a}: {e}"))
                .collect::<Vec<_>>()
                .join("; ");
            return Err(RpcError::new(
                ErrorCode::AgentExecutionFailed,
                format!("all discussion participants failed during cold start: {detail}"),
            ));
        }

        // 3. Conflict-Driven Debate Rounds (D6 own-session conflict gate + Floor Control + 3 guardrails).
        let mut last_speaker: Option<String> = None;
        while effective_turns < round_budget && !force_converge && !*ctx.cancel_rx.borrow() {
            // Drain any pending human preempt / control commands BEFORE starting the next gate scan.
            let mut human_preempted = false;
            while let Ok(cmd) = cmd_rx.try_recv() {
                match cmd {
                    RoomControlCmd::HumanPreempted => {
                        // Reset last speaker so ALL AI members re-evaluate against the persisted human constraint!
                        last_speaker = None;
                        human_preempted = true;
                    }
                    RoomControlCmd::ForceConverge => {
                        force_converge = true;
                    }
                    RoomControlCmd::ExtendRounds(extra) => {
                        round_budget = round_budget.saturating_add(extra.min(6));
                    }
                    RoomControlCmd::AddParticipant(sel) => {
                        if !room.participants.contains(&sel.agent_id) {
                            room.participants.push(sel.agent_id);
                        }
                    }
                }
            }
            if force_converge {
                break;
            }

            // Prepare fresh per-round cancellation channel so human interjection preempts in <50ms!
            let (round_tx, round_rx) = watch::channel(false);
            *floor_cancel_tx.lock().await = round_tx;

            let room_id_q = room.id.clone();
            let all_msgs = self
                .store
                .run_read(move |s| s.list_room_messages(&room_id_q))
                .await
                .unwrap_or_default();
            let latest_seq = all_msgs.last().map_or(0, |m| m.seq);
            let latest_msg_id = all_msgs.last().map(|m| m.id.clone());

            // Fan-out ultra-short JSON Conflict Gate to each participant's OWN hot scoped session (D6).
            let mut gate_handles = Vec::new();
            for aid in &room.participants {
                if !human_preempted && last_speaker.as_deref() == Some(aid.as_str()) {
                    continue;
                }
                let seen_seq = last_seen_seq.get(aid).copied().unwrap_or(0);
                let delta_msgs: Vec<&RoomMessage> = all_msgs
                    .iter()
                    .filter(|m| m.seq > seen_seq && m.reaction_kind != RoomReactionKind::PassBadge)
                    .collect();
                if delta_msgs.is_empty() && !human_preempted {
                    continue;
                }
                let delta_text = delta_msgs
                    .iter()
                    .map(|m| {
                        let who = m.agent_id.as_deref().unwrap_or("human");
                        format!("#{} [{}]: {}", m.seq, who, m.content_md)
                    })
                    .collect::<Vec<_>>()
                    .join("\n");
                let board_json = serde_json::to_string(&claims_board).unwrap_or_default();
                let gate_prompt = format!(
                    "Conflict Gate (own hot session · delta only).\n\
                     New room messages since your last scan:\n{delta_text}\n\n\
                     Current Claims Board: {board_json}\n\n\
                     Respond ONLY with compact JSON:\n\
                     {{\"action\":\"pass\"|\"interject\",\"urgency\":1|2|3,\"conflict_type\":\"code_fact\"|\"architecture\"|\"edge_case\",\"summary\":\"one-line conflict or pass reason\"}}\n\
                     Return \"pass\" if you have no concrete code contradiction or material architectural disagreement."
                );

                let engine = Arc::clone(self);
                let run_c = run.clone();
                let room_id = room.id.clone();
                let aid_c = aid.clone();
                let cwd = ctx.cwd.clone();
                let combined_cancel = merge_cancel_receivers(ctx.cancel_rx.clone(), round_rx.clone());
                let node_id = nodes
                    .iter()
                    .find(|n| n.agent_id.as_deref() == Some(aid_c.as_str()))
                    .map(|n| n.id.clone())
                    .unwrap_or_else(|| nodes.first().map(|n| n.id.clone()).unwrap_or_default());

                gate_handles.push(tokio::spawn(async move {
                    let raw = engine
                        .run_room_agent_call(
                            &run_c,
                            &node_id,
                            &room_id,
                            &aid_c,
                            &cwd,
                            "DiscussionConflictGate",
                            &gate_prompt,
                            Some("low"),
                            combined_cancel,
                        )
                        .await
                        .map_err(|err| (aid_c.clone(), err))?;
                    let vote = parse_json_loose::<ConflictGateVote>(&raw).unwrap_or(ConflictGateVote {
                        action: "pass".to_owned(),
                        urgency: 1,
                        conflict_type: "edge_case".to_owned(),
                        summary: "parsed fallback pass".to_owned(),
                    });
                    Ok::<_, (String, RpcError)>((aid_c, vote))
                }));
            }

            let mut interjectors: Vec<(String, ConflictGateVote)> = Vec::new();
            let mut pass_agents: Vec<String> = Vec::new();
            let mut gate_failures: Vec<(String, String)> = Vec::new();
            for h in gate_handles {
                if *round_rx.borrow() || *ctx.cancel_rx.borrow() {
                    break;
                }
                match h.await {
                    Ok(Ok((aid, vote))) => {
                        last_seen_seq.insert(aid.clone(), latest_seq);
                        if vote.is_interject() {
                            interjectors.push((aid, vote));
                        } else {
                            pass_agents.push(aid);
                            total_gate_tokens_saved_note += 1;
                        }
                    }
                    Ok(Err((aid, err))) => {
                        gate_failures.push((aid, err.detail));
                    }
                    Err(join_err) => {
                        gate_failures.push(("participant".to_owned(), join_err.to_string()));
                    }
                }
            }

            // If human preempted mid-gate, immediately loop to process the human interjection!
            if *round_rx.borrow() {
                continue;
            }

            // Emit silent pass badges (ZERO prose chatter).
            for p_aid in &pass_agents {
                let _ = self
                    .append_and_emit_room_msg(
                        &room.id,
                        RoomSenderKind::Participant,
                        Some(p_aid),
                        latest_msg_id.as_deref(),
                        &[],
                        RoomReactionKind::PassBadge,
                        "已认同，无实质异议",
                    )
                    .await;
            }

            // Guardrail 2: Full-room pass -> natural convergence ONLY if no participant errored!
            // Never turn participant execution failures into fake Consensus.
            if interjectors.is_empty() {
                if gate_failures.is_empty() {
                    for c in &mut claims_board.entries {
                        if c.status == ClaimStatus::ActiveDispute {
                            c.status = ClaimStatus::Consensus;
                        }
                    }
                } else {
                    let failure_note = gate_failures
                        .iter()
                        .map(|(a, e)| format!("{a}: {e}"))
                        .collect::<Vec<_>>()
                        .join("；");
                    let _ = self
                        .append_and_emit_room_msg(
                            &room.id,
                            RoomSenderKind::Moderator,
                            Some(&room.moderator_agent_id),
                            latest_msg_id.as_deref(),
                            &[],
                            RoomReactionKind::Evidence,
                            &format!("部分执行者本轮响应失败，未自动标为共识：{failure_note}"),
                        )
                        .await;
                    if open_tradeoffs.is_empty() {
                        open_tradeoffs.push(OpenTradeoff {
                            id: format!("tradeoff_err_{}", open_tradeoffs.len() + 1),
                            question: format!("部分参与者在讨论中出错（{failure_note}），请确认后续处理"),
                            options: vec![
                                TradeoffOption {
                                    id: "opt_accept_partial".to_owned(),
                                    label: "采纳现有已发言方案".to_owned(),
                                    agent_id: Some(room.moderator_agent_id.clone()),
                                    evidence: "按现有观点继续执行".to_owned(),
                                    cost: "缺少失败参与者的交叉复核".to_owned(),
                                },
                                TradeoffOption {
                                    id: "opt_retry_more".to_owned(),
                                    label: "排查后追加讨论轮次".to_owned(),
                                    agent_id: None,
                                    evidence: failure_note,
                                    cost: "需要重新触发补充轮次".to_owned(),
                                },
                            ],
                            chosen_option_id: None,
                        });
                    }
                }
                break;
            }

            // Deterministic Floor Controller: highest priority interjector wins the floor!
            interjectors.sort_by_key(|a| std::cmp::Reverse(a.1.floor_priority()));
            let (winner_aid, winner_vote) = interjectors.remove(0);

            // Guardrail 1: Anti-ping-pong check (same claim debated >= 2 rounds with no new code facts -> Open Trade-off!).
            let matching_claim = claims_board.entries.iter_mut().find(|c| {
                c.status == ClaimStatus::ActiveDispute
                    && c.round_count >= MAX_PING_PONG_ROUNDS_PER_CLAIM
            });
            if let Some(stalled) = matching_claim
                && winner_vote.conflict_type != "code_fact"
            {
                stalled.status = ClaimStatus::ActiveDispute;
                let tradeoff_id = format!("tradeoff_{}", open_tradeoffs.len() + 1);
                if !open_tradeoffs.iter().any(|t| t.question == stalled.text) {
                    open_tradeoffs.push(OpenTradeoff {
                        id: tradeoff_id,
                        question: stalled.text.clone(),
                        options: vec![
                            TradeoffOption {
                                id: "opt_a".to_owned(),
                                label: format!(
                                    "采用 {} 方案",
                                    stalled
                                        .proponent_agent_id
                                        .as_deref()
                                        .unwrap_or(&room.moderator_agent_id)
                                ),
                                agent_id: stalled.proponent_agent_id.clone(),
                                evidence: stalled.evidence_refs.join(", "),
                                cost: "保留当前主张架构".to_owned(),
                            },
                            TradeoffOption {
                                id: "opt_b".to_owned(),
                                label: format!("采用 {winner_aid} 建议"),
                                agent_id: Some(winner_aid.clone()),
                                evidence: winner_vote.summary.clone(),
                                cost: "按反方权衡调整".to_owned(),
                            },
                        ],
                        chosen_option_id: None,
                    });
                }
                effective_turns += 1;
                if open_tradeoffs.len() >= 2 {
                    break;
                }
                continue;
            }

            // Grant floor to winner (read-only code inspection permitted to cite real `file:line`).
            let speak_prompt = format!(
                "You won the floor in Discussion Room `{}` for a `{}` conflict: {}.\n\
                 Provide a concise, evidence-backed rebuttal (<= 180 words). Cite concrete workspace `file:line` paths you verified. Do NOT praise or repeat settled points.",
                room.id, winner_vote.conflict_type, winner_vote.summary
            );
            let combined_cancel = merge_cancel_receivers(ctx.cancel_rx.clone(), round_rx.clone());
            let node_id = nodes
                .iter()
                .find(|n| n.agent_id.as_deref() == Some(winner_aid.as_str()))
                .map(|n| n.id.clone())
                .unwrap_or_else(|| nodes.first().map(|n| n.id.clone()).unwrap_or_default());

            if let Ok(rebuttal) = self
                .run_room_agent_call(
                    run,
                    &node_id,
                    &room.id,
                    &winner_aid,
                    &ctx.cwd,
                    "DiscussionRebuttal",
                    &speak_prompt,
                    None,
                    combined_cancel,
                )
                .await
            {
                if *round_rx.borrow() {
                    // Human preempted while speaker was mid-thought -> drop stale draft and service human immediately!
                    continue;
                }
                let refs = filter_verified_anchors(&[], &rebuttal, &ctx.cwd);
                let _ = self
                    .append_and_emit_room_msg(
                        &room.id,
                        if winner_aid == room.moderator_agent_id {
                            RoomSenderKind::Moderator
                        } else {
                            RoomSenderKind::Participant
                        },
                        Some(&winner_aid),
                        latest_msg_id.as_deref(),
                        &refs,
                        RoomReactionKind::Rebuttal,
                        &rebuttal,
                    )
                    .await;

                // Update Claims Board round count and evidence anchors.
                if let Some(claim) = claims_board
                    .entries
                    .iter_mut()
                    .find(|c| c.status == ClaimStatus::ActiveDispute)
                {
                    claim.round_count += 1;
                    for r in &refs {
                        if !claim.evidence_refs.contains(r) {
                            claim.evidence_refs.push(r.clone());
                        }
                    }
                } else {
                    claims_board.entries.push(ClaimEntry {
                        id: format!("claim_{}", claims_board.entries.len() + 1),
                        text: winner_vote.summary.clone(),
                        status: ClaimStatus::ActiveDispute,
                        proponent_agent_id: Some(winner_aid.clone()),
                        evidence_refs: refs,
                        round_count: 1,
                    });
                }

                last_speaker = Some(winner_aid);
                effective_turns += 1;
                let rid_u = room.id.clone();
                let cb_u = claims_board.clone();
                if let Ok(updated) = self
                    .store
                    .run_write(move |s| {
                        s.update_discussion_room(
                            &rid_u,
                            None,
                            Some(&cb_u),
                            None,
                            None,
                            Some(effective_turns),
                        )
                    })
                    .await
                {
                    *room = updated.clone();
                    self.emit(PushEvent::DiscussionUpdated(updated));
                }
            }
        }

        // 4. Stealth Host Convergence -> structured `DecisionPacket`!
        let room_id_final = room.id.clone();
        let final_msgs = self
            .store
            .run_read(move |s| s.list_room_messages(&room_id_final))
            .await
            .unwrap_or_default();
        let packet = self
            .build_decision_packet(
                run,
                room,
                &claims_board,
                &final_msgs,
                open_tradeoffs,
                total_gate_tokens_saved_note,
                &ctx.cwd,
            )
            .await;

        let final_status = if packet
            .open_tradeoffs
            .iter()
            .any(|t| t.chosen_option_id.is_none())
        {
            DiscussionRoomStatus::AwaitingDecision
        } else {
            DiscussionRoomStatus::Settled
        };

        let _ = self
            .append_and_emit_room_msg(
                &room.id,
                RoomSenderKind::Moderator,
                Some(&room.moderator_agent_id),
                None,
                &packet.evidence_anchors,
                RoomReactionKind::Converge,
                &packet.summary_md,
            )
            .await;

        let rid_save = room.id.clone();
        let cb_save = claims_board.clone();
        let pkt_save = packet.clone();
        let parts_save = room.participants.clone();
        if let Ok(updated) = self
            .store
            .run_write(move |s| {
                s.update_discussion_room(
                    &rid_save,
                    Some(&parts_save),
                    Some(&cb_save),
                    Some(&pkt_save),
                    Some(final_status),
                    Some(effective_turns),
                )
            })
            .await
        {
            *room = updated.clone();
            self.emit(PushEvent::DiscussionUpdated(updated));
        }

        // G3: Commit ONLY the structured DecisionPacket into Layer 1 ThreadLedger (zero chatter!).
        if let Some(ledger) = commit_decision_packet_to_ledger(
            &self.store,
            &run.thread_id,
            &run.id,
            &packet,
            &ctx.cwd,
        )
        .await
        {
            self.emit(PushEvent::ThreadLedgerUpdated(ledger));
        }

        // Mark run_nodes succeeded cleanly so thread snapshot reflects completion.
        for n in nodes {
            let nid = n.id.clone();
            let out_md = packet.summary_md.clone();
            if let Ok(done) = self
                .store
                .run_write(move |s| {
                    s.update_run_node(
                        &nid,
                        legato_protocol::NodeStatus::Succeeded,
                        Some(&out_md),
                        Some(0),
                        None,
                        None,
                        None,
                    )
                })
                .await
            {
                self.emit(PushEvent::RunNodeUpdated(done));
            }
        }

        Ok(format_decision_packet_summary(room, &packet))
    }

    #[allow(clippy::too_many_arguments)]
    async fn build_decision_packet(
        &self,
        _run: &Run,
        room: &DiscussionRoom,
        board: &ClaimsBoard,
        msgs: &[RoomMessage],
        open_tradeoffs: Vec<OpenTradeoff>,
        pass_count: u32,
        cwd: &Path,
    ) -> DecisionPacket {
        let mut anchors: Vec<String> = Vec::new();
        for m in msgs {
            for r in &m.evidence_refs {
                if !anchors.contains(r) {
                    anchors.push(r.clone());
                }
            }
            for a in extract_file_line_anchors(&m.content_md, cwd) {
                let formatted = match a.line {
                    Some(ln) => format!("{}:{ln}", a.path),
                    None => a.path,
                };
                if !anchors.contains(&formatted) {
                    anchors.push(formatted);
                }
            }
        }

        let transcript: String = msgs
            .iter()
            .filter(|m| m.reaction_kind != RoomReactionKind::PassBadge)
            .map(|m| {
                let who = m.agent_id.as_deref().unwrap_or("human");
                format!("[{who}]: {}", m.content_md.chars().take(300).collect::<String>())
            })
            .collect::<Vec<_>>()
            .join("\n");

        if !self.uses_mock_only_agents()
            && let Ok(parsed) = self
                .small_model
                .generate_json::<PacketJson>(
                    "Distill this multi-agent code discussion into JSON: \
                     {summary_md, consensus[], rejected_pitfalls[], evidence_anchors[], recommended_next_action}. \
                     Keep concise and strictly grounded.",
                    &format!("Topic: {}\nTranscript:\n{transcript}", room.topic),
                )
                .await
        {
            for r in parsed.evidence_anchors {
                if !anchors.contains(&r) {
                    anchors.push(r);
                }
            }
            return DecisionPacket {
                summary_md: if parsed.summary_md.trim().is_empty() {
                    format!("已完成讨论（{} 次交锋，{} 次静默 pass）。", room.round_count, pass_count)
                } else {
                    parsed.summary_md
                },
                consensus: parsed.consensus,
                open_tradeoffs,
                rejected_pitfalls: parsed.rejected_pitfalls,
                evidence_anchors: anchors,
                recommended_next_action: if parsed.recommended_next_action.trim().is_empty() {
                    default_next_action(room)
                } else {
                    parsed.recommended_next_action
                },
            };
        }

        // Deterministic fallback packet when SmallModel is unconfigured.
        // Only genuinely settled Consensus claims enter `consensus` (never failed/unresolved disputes).
        let consensus: Vec<String> = board
            .entries
            .iter()
            .filter(|c| c.status == ClaimStatus::Consensus)
            .map(|c| c.text.clone())
            .take(5)
            .collect();
        let rejected_pitfalls: Vec<String> = board
            .entries
            .iter()
            .filter(|c| c.status == ClaimStatus::Refuted)
            .map(|c| c.text.clone())
            .collect();
        let summary_md = if consensus.is_empty() {
            format!(
                "讨论已收束（{} 位执行者 · {} 次交锋 · {} 次静默 pass）。",
                room.participants.len(),
                msgs.iter()
                    .filter(|m| m.reaction_kind == RoomReactionKind::Rebuttal)
                    .count(),
                pass_count
            )
        } else {
            format!("达成 {} 项共识：{}", consensus.len(), consensus.join("；"))
        };

        DecisionPacket {
            summary_md,
            consensus,
            open_tradeoffs,
            rejected_pitfalls,
            evidence_anchors: anchors,
            recommended_next_action: default_next_action(room),
        }
    }

    #[allow(clippy::too_many_arguments)]
    async fn run_room_agent_call(
        &self,
        run: &Run,
        node_id: &str,
        room_id: &str,
        agent_id: &str,
        cwd: &Path,
        role_label: &str,
        prompt: &str,
        reasoning_effort: Option<&str>,
        cancel_rx: watch::Receiver<bool>,
    ) -> Result<String, RpcError> {
        let slot = current_slot_for_run(&self.agents, agent_id, None, None);
        let slot_key = execution_slot_key(&slot);
        let slot_label = slot
            .label
            .clone()
            .unwrap_or_else(|| format_slot_label(&self.agents, agent_id, &slot.binding));
        let adapter = self
            .agents
            .resolve_for_binding(agent_id, Some(&slot.binding))?;

        // G6: Strictly use scoped `BindingScopeKind::Discuss` keyed by `room_id` so `main` binding is NEVER touched!
        let tid = run.thread_id.clone();
        let rid_scope = room_id.to_owned();
        let aid = agent_id.to_owned();
        let resume_sid = self
            .store
            .run_read(move |s| {
                Ok(s
                    .get_scoped_native_binding(&tid, BindingScopeKind::Discuss, &rid_scope, &aid)?
                    .map(|(sid, _, _)| sid))
            })
            .await
            .ok()
            .flatten();

        let (tx, _rx) = mpsc::unbounded_channel::<String>();
        let (ws_id, ws_name, thr_title) = self.thread_context_meta(&run.thread_id);
        // Route Discussion participants through Context Spine so workspace rules, relevant
        // memories, and ThreadLedger are respected (only on initial room session turn; subsequent
        // turns reuse the hot `BindingScopeKind::Discuss` session!).
        let spine_ctx = if resume_sid.is_none() {
            let tid_sp = run.thread_id.clone();
            let rid_sp = run.id.clone();
            let aid_sp = agent_id.to_owned();
            let ws_sp = ws_id.clone();
            let cwd_sp = cwd.to_path_buf();
            let prompt_sp = run.prompt.clone();
            let sk_sp = slot_key.clone();
            let r_scope = room_id.to_owned();
            self.store
                .run_read(move |s| {
                    Ok(prepare_agent_context(
                        s,
                        ContextSpineInput {
                            workspace_id: &ws_sp,
                            thread_id: &tid_sp,
                            run_id: &rid_sp,
                            target_agent_id: &aid_sp,
                            target_slot_key: Some(&sk_sp),
                            cwd: &cwd_sp,
                            prompt: &prompt_sp,
                            references: &[],
                            excluded_memory_ids: &[],
                            binding_scope_kind: BindingScopeKind::Discuss,
                            binding_scope_id: &r_scope,
                        },
                    )
                    .ok()
                    .and_then(|p| p.system_context))
                })
                .await
                .ok()
                .flatten()
        } else {
            None
        };
        let room_instructions = format!(
            "You are participating in Legato ReadOnly Discussion Room `{room_id}`. \
             Inspect real files when citing evidence (`file:line`). Be concise, direct, and never modify files."
        );
        let full_system_context = match spine_ctx {
            Some(spine) => format!("{spine}\n\n{room_instructions}"),
            None => room_instructions,
        };
        let req = AdapterRunRequest {
            agent_id: agent_id.to_owned(),
            model: slot.model.clone(),
            reasoning_effort: reasoning_effort.map(str::to_owned),
            prompt: prompt.to_owned(),
            system_context: Some(full_system_context),
            resume_session_id: resume_sid,
            isolation_mode: IsolationMode::ReadOnly,
            cwd: cwd.to_path_buf(),
            role_label: role_label.to_owned(),
            binding_override: Some(slot.binding.clone()),
            attention_ctx: Some(BridgeAttentionContext {
                native_session_epoch: None,
                run_epoch: Some(run.run_epoch),
                attempt_count: None,
                attention: Arc::clone(&self.attention),
                workspace_id: ws_id,
                workspace_name: ws_name,
                thread_id: run.thread_id.clone(),
                thread_title: thr_title,
                run_id: run.id.clone(),
                node_id: node_id.to_owned(),
                agent_id: agent_id.to_owned(),
                slot_key: Some(slot_key.clone()),
                slot_label: Some(slot_label),
                original_input: run.prompt.clone(),
                permission_mode: PermissionMode::ReadOnly,
                native_permission: None,
                permission_risk_tier: legato_protocol::PermissionRiskTier::ReadOnly,
                smart_risk_assist: false,
                cancel_rx,
                steer_rx: None,
                compacting: None,
                custom_acp_spec: self.agents.custom_acp_spec_for(agent_id),
            }),
            mcp_injection: None,
            native_permission: None,
            disable_claude_auto_memory: false,
        };

        let out = adapter.run_streaming(req, tx).await?;
        if let Some(sid) = out.native_session_id {
            let tid_s = run.thread_id.clone();
            let rid_s = room_id.to_owned();
            let aid_s = agent_id.to_owned();
            let cwd_s = cwd.display().to_string();
            let meta = serde_json::json!({ "slot_key": slot_key, "room_id": room_id }).to_string();
            let _ = self
                .store
                .run_write(move |s| {
                    s.upsert_scoped_native_binding(
                        &tid_s,
                        BindingScopeKind::Discuss,
                        &rid_s,
                        &aid_s,
                        &sid,
                        &cwd_s,
                        0,
                        &meta,
                    )
                })
                .await;
        }
        Ok(out.full_text)
    }

    #[allow(clippy::too_many_arguments)]
    async fn append_and_emit_room_msg(
        &self,
        room_id: &str,
        sender_kind: RoomSenderKind,
        agent_id: Option<&str>,
        reply_to_msg_id: Option<&str>,
        evidence_refs: &[String],
        reaction_kind: RoomReactionKind,
        content_md: &str,
    ) -> Result<RoomMessage, RpcError> {
        let rid = room_id.to_owned();
        let aid = agent_id.map(str::to_owned);
        let reply_to = reply_to_msg_id.map(str::to_owned);
        let refs = evidence_refs.to_vec();
        let content = content_md.to_owned();
        let msg = self
            .store
            .run_write(move |s| {
                s.append_room_message(
                    &rid,
                    sender_kind,
                    aid.as_deref(),
                    reply_to.as_deref(),
                    &refs,
                    reaction_kind,
                    &content,
                )
            })
            .await
            .map_err(RpcError::from)?;
        self.emit(PushEvent::RoomMessageCreated(msg.clone()));
        Ok(msg)
    }

    // -----------------------------------------------------------------------
    // Interactive Discussion Room Controls (RPC entrypoints via RunService)
    // -----------------------------------------------------------------------

    pub async fn get_discussion_detail(
        &self,
        room_id: &str,
    ) -> Result<DiscussionDetailResult, RpcError> {
        let rid = room_id.to_owned();
        self.store
            .run_read(move |s| {
                let room = s.get_discussion_room(&rid)?;
                let messages = s.list_room_messages(&rid)?;
                Ok(DiscussionDetailResult { room, messages })
            })
            .await
            .map_err(RpcError::from)
    }

    /// Human real-time interjection with <500ms preempt of any queued/in-flight floor activity.
    /// Persists the human message ONCE (avoiding duplicate rendering) and wakes active room loops.
    pub async fn interject_discussion(
        &self,
        params: DiscussionInterjectParams,
    ) -> Result<RoomMessage, RpcError> {
        let text = params.content.trim().to_owned();
        if text.is_empty() {
            return Err(RpcError::new(
                ErrorCode::InvalidParams,
                "interjection content cannot be empty",
            ));
        }

        let persisted = self
            .append_and_emit_room_msg(
                &params.room_id,
                RoomSenderKind::Human,
                None,
                None,
                &[],
                RoomReactionKind::HumanPreempt,
                &text,
            )
            .await?;

        // If the room is currently active in-memory, preempt immediately (<10ms) so the loop
        // picks up the already-persisted human message without inserting a duplicate!
        let active = self.active_rooms.lock().await.get(&params.room_id).cloned();
        if let Some(handle) = active {
            let _ = handle.floor_cancel_tx.lock().await.send(true);
            let _ = handle.cmd_tx.send(RoomControlCmd::HumanPreempted);
        }

        Ok(persisted)
    }

    pub async fn converge_discussion(
        self: &Arc<Self>,
        params: DiscussionConvergeParams,
    ) -> Result<DiscussionRoom, RpcError> {
        let admission = self.admission().await?;
        let extra = params.extra_rounds.unwrap_or(0);
        let active_handle = self.active_rooms.lock().await.get(&params.room_id).cloned();
        if let Some(handle) = active_handle.as_ref() {
            if extra > 0 {
                let _ = handle.cmd_tx.send(RoomControlCmd::ExtendRounds(extra));
            } else {
                let _ = handle.floor_cancel_tx.lock().await.send(true);
                let _ = handle.cmd_tx.send(RoomControlCmd::ForceConverge);
            }
        }
        let rid = params.room_id.clone();
        let updated = self
            .store
            .run_write(move |s| {
                let status = if extra > 0 {
                    DiscussionRoomStatus::Running
                } else {
                    DiscussionRoomStatus::Settled
                };
                s.update_discussion_room(&rid, None, None, None, Some(status), None)
            })
            .await
            .map_err(RpcError::from)?;
        self.emit(PushEvent::DiscussionUpdated(updated.clone()));

        // If the user requested "+N Rounds" on an already settled/awaiting room, actually restart
        // a continuation debate loop in the background instead of leaving the room stuck in Running!
        if extra > 0 && active_handle.is_none() {
            let engine = Arc::clone(self);
            let mut room_cont = updated.clone();
            let extra_capped = extra.min(6);
            let cancel_rx = self.inline_worker(&admission);
            tokio::spawn(async move {
                let rid_q = room_cont.run_id.clone();
                let tid_q = room_cont.thread_id.clone();
                let loaded = engine
                    .store
                    .run_read(move |s| {
                        let run = s.get_run(&rid_q)?;
                        let nodes = s.list_run_nodes_for_run(&rid_q)?;
                        let thread = s.get_thread(&tid_q)?;
                        let ws = s.get_workspace(&thread.workspace_id)?;
                        Ok((run, nodes, std::path::PathBuf::from(ws.root_path)))
                    })
                    .await;
                let Ok((run, nodes, cwd)) = loaded else {
                    return;
                };
                let (cmd_tx, mut cmd_rx) = mpsc::unbounded_channel::<RoomControlCmd>();
                let (initial_floor_tx, _) = watch::channel(false);
                let floor_cancel_tx = Arc::new(Mutex::new(initial_floor_tx));
                engine.active_rooms.lock().await.insert(
                    room_cont.id.clone(),
                    ActiveRoomHandle {
                        cmd_tx,
                        floor_cancel_tx: Arc::clone(&floor_cancel_tx),
                    },
                );
                let _ = engine
                    .continue_discussion_rounds(
                        &run,
                        &nodes,
                        &cwd,
                        &mut room_cont,
                        &mut cmd_rx,
                        &floor_cancel_tx,
                        cancel_rx,
                        extra_capped,
                    )
                    .await;
                engine.active_rooms.lock().await.remove(&room_cont.id);
            });
        }
        Ok(updated)
    }

    #[allow(clippy::too_many_arguments)]
    async fn continue_discussion_rounds(
        self: &Arc<Self>,
        run: &Run,
        nodes: &[RunNode],
        cwd: &Path,
        room: &mut DiscussionRoom,
        cmd_rx: &mut mpsc::UnboundedReceiver<RoomControlCmd>,
        floor_cancel_tx: &Arc<Mutex<watch::Sender<bool>>>,
        cancel_rx: watch::Receiver<bool>,
        extra_rounds: u32,
    ) -> Result<(), RpcError> {
        let mut claims_board = room.claims_board.clone();
        let mut last_seen_seq: HashMap<String, i64> = HashMap::new();
        let mut round_budget = extra_rounds.max(1);
        let mut effective_turns: u32 = 0;
        let mut force_converge = false;
        let open_tradeoffs = room
            .decision_packet
            .as_ref()
            .map(|p| p.open_tradeoffs.clone())
            .unwrap_or_default();
        let mut pass_count = 0u32;

        // Re-open all disputes for the continuation debate.
        for c in &mut claims_board.entries {
            if c.status == ClaimStatus::Consensus {
                c.status = ClaimStatus::ActiveDispute;
            }
        }
        let mut last_speaker: Option<String> = None;

        while effective_turns < round_budget && !force_converge && !*cancel_rx.borrow() {
            let mut human_preempted = effective_turns == 0;
            while let Ok(cmd) = cmd_rx.try_recv() {
                match cmd {
                    RoomControlCmd::HumanPreempted => {
                        last_speaker = None;
                        human_preempted = true;
                    }
                    RoomControlCmd::ForceConverge => force_converge = true,
                    RoomControlCmd::ExtendRounds(more) => {
                        round_budget = round_budget.saturating_add(more.min(6));
                    }
                    RoomControlCmd::AddParticipant(sel) => {
                        if !room.participants.contains(&sel.agent_id) {
                            room.participants.push(sel.agent_id);
                        }
                    }
                }
            }
            if force_converge {
                break;
            }

            let (round_tx, round_rx) = watch::channel(false);
            *floor_cancel_tx.lock().await = round_tx;

            let room_id_q = room.id.clone();
            let all_msgs = self
                .store
                .run_read(move |s| s.list_room_messages(&room_id_q))
                .await
                .unwrap_or_default();
            let latest_seq = all_msgs.last().map_or(0, |m| m.seq);
            let latest_msg_id = all_msgs.last().map(|m| m.id.clone());

            let mut gate_handles = Vec::new();
            for aid in &room.participants {
                if !human_preempted && last_speaker.as_deref() == Some(aid.as_str()) {
                    continue;
                }
                let seen_seq = last_seen_seq.get(aid).copied().unwrap_or(0);
                let delta_msgs: Vec<&RoomMessage> = all_msgs
                    .iter()
                    .filter(|m| m.seq > seen_seq && m.reaction_kind != RoomReactionKind::PassBadge)
                    .collect();
                let delta_text = delta_msgs
                    .iter()
                    .rev()
                    .take(8)
                    .rev()
                    .map(|m| {
                        let who = m.agent_id.as_deref().unwrap_or("human");
                        format!("#{} [{}]: {}", m.seq, who, m.content_md)
                    })
                    .collect::<Vec<_>>()
                    .join("\n");
                let board_json = serde_json::to_string(&claims_board).unwrap_or_default();
                let gate_prompt = format!(
                    "Continuation Conflict Gate (own hot session).\n\
                     Recent room messages:\n{delta_text}\n\n\
                     Current Claims Board: {board_json}\n\n\
                     Respond ONLY with compact JSON:\n\
                     {{\"action\":\"pass\"|\"interject\",\"urgency\":1|2|3,\"conflict_type\":\"code_fact\"|\"architecture\"|\"edge_case\",\"summary\":\"one-line conflict or pass reason\"}}"
                );

                let engine = Arc::clone(self);
                let run_c = run.clone();
                let room_id = room.id.clone();
                let aid_c = aid.clone();
                let cwd_c = cwd.to_path_buf();
                let combined_cancel = merge_cancel_receivers(cancel_rx.clone(), round_rx.clone());
                let node_id = nodes
                    .iter()
                    .find(|n| n.agent_id.as_deref() == Some(aid_c.as_str()))
                    .map(|n| n.id.clone())
                    .unwrap_or_else(|| nodes.first().map(|n| n.id.clone()).unwrap_or_default());

                gate_handles.push(tokio::spawn(async move {
                    let raw = engine
                        .run_room_agent_call(
                            &run_c,
                            &node_id,
                            &room_id,
                            &aid_c,
                            &cwd_c,
                            "DiscussionConflictGate",
                            &gate_prompt,
                            Some("low"),
                            combined_cancel,
                        )
                        .await
                        .map_err(|err| (aid_c.clone(), err))?;
                    let vote = parse_json_loose::<ConflictGateVote>(&raw).unwrap_or(ConflictGateVote {
                        action: "pass".to_owned(),
                        urgency: 1,
                        conflict_type: "edge_case".to_owned(),
                        summary: "parsed fallback pass".to_owned(),
                    });
                    Ok::<_, (String, RpcError)>((aid_c, vote))
                }));
            }

            let mut interjectors: Vec<(String, ConflictGateVote)> = Vec::new();
            let mut gate_failures = 0usize;
            for h in gate_handles {
                if *round_rx.borrow() || *cancel_rx.borrow() {
                    break;
                }
                match h.await {
                    Ok(Ok((aid, vote))) => {
                        last_seen_seq.insert(aid.clone(), latest_seq);
                        if vote.is_interject() {
                            interjectors.push((aid, vote));
                        } else {
                            pass_count += 1;
                        }
                    }
                    _ => gate_failures += 1,
                }
            }
            if *round_rx.borrow() {
                continue;
            }
            if interjectors.is_empty() {
                if gate_failures == 0 {
                    for c in &mut claims_board.entries {
                        if c.status == ClaimStatus::ActiveDispute {
                            c.status = ClaimStatus::Consensus;
                        }
                    }
                }
                break;
            }

            interjectors.sort_by_key(|a| std::cmp::Reverse(a.1.floor_priority()));
            let (winner_aid, winner_vote) = interjectors.remove(0);
            let speak_prompt = format!(
                "You won the floor in continuation round of Discussion Room `{}` for a `{}` conflict: {}.\n\
                 Provide a concise, evidence-backed rebuttal (<= 180 words).",
                room.id, winner_vote.conflict_type, winner_vote.summary
            );
            let combined_cancel = merge_cancel_receivers(cancel_rx.clone(), round_rx.clone());
            let node_id = nodes
                .iter()
                .find(|n| n.agent_id.as_deref() == Some(winner_aid.as_str()))
                .map(|n| n.id.clone())
                .unwrap_or_else(|| nodes.first().map(|n| n.id.clone()).unwrap_or_default());

            if let Ok(rebuttal) = self
                .run_room_agent_call(
                    run,
                    &node_id,
                    &room.id,
                    &winner_aid,
                    cwd,
                    "DiscussionRebuttal",
                    &speak_prompt,
                    None,
                    combined_cancel,
                )
                .await
            {
                if *round_rx.borrow() {
                    continue;
                }
                let refs = filter_verified_anchors(&[], &rebuttal, cwd);
                let _ = self
                    .append_and_emit_room_msg(
                        &room.id,
                        if winner_aid == room.moderator_agent_id {
                            RoomSenderKind::Moderator
                        } else {
                            RoomSenderKind::Participant
                        },
                        Some(&winner_aid),
                        latest_msg_id.as_deref(),
                        &refs,
                        RoomReactionKind::Rebuttal,
                        &rebuttal,
                    )
                    .await;
                last_speaker = Some(winner_aid);
                effective_turns += 1;
            }
        }

        let room_id_final = room.id.clone();
        let final_msgs = self
            .store
            .run_read(move |s| s.list_room_messages(&room_id_final))
            .await
            .unwrap_or_default();
        let packet = self
            .build_decision_packet(
                run,
                room,
                &claims_board,
                &final_msgs,
                open_tradeoffs,
                pass_count,
                cwd,
            )
            .await;
        let final_status = if packet
            .open_tradeoffs
            .iter()
            .any(|t| t.chosen_option_id.is_none())
        {
            DiscussionRoomStatus::AwaitingDecision
        } else {
            DiscussionRoomStatus::Settled
        };
        let rid_save = room.id.clone();
        let cb_save = claims_board;
        let pkt_save = packet.clone();
        let total_rounds = room.round_count.saturating_add(effective_turns);
        if let Ok(updated) = self
            .store
            .run_write(move |s| {
                s.update_discussion_room(
                    &rid_save,
                    None,
                    Some(&cb_save),
                    Some(&pkt_save),
                    Some(final_status),
                    Some(total_rounds),
                )
            })
            .await
        {
            *room = updated.clone();
            self.emit(PushEvent::DiscussionUpdated(updated));
        }
        if let Some(ledger) =
            commit_decision_packet_to_ledger(&self.store, &run.thread_id, &run.id, &packet, cwd)
                .await
        {
            self.emit(PushEvent::ThreadLedgerUpdated(ledger));
        }
        Ok(())
    }

    /// 1-Click Trade-off Decision (D3 / §5.2): records user's choice on an `OpenTradeoff`,
    /// commits it to `ThreadLedger`, and marks room `Settled` when all trade-offs are resolved.
    pub async fn decide_discussion_tradeoff(
        &self,
        params: DiscussionDecideTradeoffParams,
    ) -> Result<DiscussionRoom, RpcError> {
        let rid = params.room_id.clone();
        let (mut room, ws_root) = self
            .store
            .run_read(move |s| {
                let room = s.get_discussion_room(&rid)?;
                let thread = s.get_thread(&room.thread_id)?;
                let ws = s.get_workspace(&thread.workspace_id)?;
                Ok((room, std::path::PathBuf::from(ws.root_path)))
            })
            .await
            .map_err(RpcError::from)?;

        let mut packet = room.decision_packet.clone().unwrap_or_default();
        let mut chosen_summary = None;
        for t in &mut packet.open_tradeoffs {
            if t.id == params.tradeoff_id {
                t.chosen_option_id = Some(params.option_id.clone());
                if let Some(opt) = t.options.iter().find(|o| o.id == params.option_id) {
                    let line = format!("用户拍板「{}」-> {}", t.question, opt.label);
                    if !packet.consensus.contains(&line) {
                        packet.consensus.push(line.clone());
                    }
                    chosen_summary = Some(line);
                }
            }
        }
        let all_resolved = packet
            .open_tradeoffs
            .iter()
            .all(|t| t.chosen_option_id.is_some());
        let next_status = if all_resolved {
            DiscussionRoomStatus::Settled
        } else {
            DiscussionRoomStatus::AwaitingDecision
        };

        let rid_u = room.id.clone();
        let pkt_u = packet.clone();
        room = self
            .store
            .run_write(move |s| {
                s.update_discussion_room(&rid_u, None, None, Some(&pkt_u), Some(next_status), None)
            })
            .await
            .map_err(RpcError::from)?;
        self.emit(PushEvent::DiscussionUpdated(room.clone()));

        if let Some(line) = chosen_summary {
            let _ = self
                .append_and_emit_room_msg(
                    &room.id,
                    RoomSenderKind::Human,
                    None,
                    None,
                    &[],
                    RoomReactionKind::Converge,
                    &line,
                )
                .await;
            if let Some(ledger) = commit_decision_packet_to_ledger(
                &self.store,
                &room.thread_id,
                &room.run_id,
                &packet,
                &ws_root,
            )
            .await
            {
                self.emit(PushEvent::ThreadLedgerUpdated(ledger));
            }
        }
        Ok(room)
    }

    pub async fn add_discussion_participant(
        &self,
        params: DiscussionAddParticipantParams,
    ) -> Result<DiscussionRoom, RpcError> {
        if let Some(handle) = self.active_rooms.lock().await.get(&params.room_id).cloned() {
            let _ = handle
                .cmd_tx
                .send(RoomControlCmd::AddParticipant(params.agent.clone()));
        }
        let rid = params.room_id.clone();
        let aid = params.agent.agent_id.clone();
        let updated = self
            .store
            .run_write(move |s| {
                let mut room = s.get_discussion_room(&rid)?;
                if !room.participants.contains(&aid) {
                    room.participants.push(aid);
                }
                s.update_discussion_room(&rid, Some(&room.participants), None, None, None, None)
            })
            .await
            .map_err(RpcError::from)?;
        self.emit(PushEvent::DiscussionUpdated(updated.clone()));
        Ok(updated)
    }
}

fn default_next_action(room: &DiscussionRoom) -> String {
    if room.parked_compare_run_id.is_some() {
        "fuse_parked_compare".to_owned()
    } else {
        "implement".to_owned()
    }
}

fn format_stance_message(pos: &str, concern: &str) -> String {
    let p = pos.trim();
    let c = concern.trim();
    if p.is_empty() && c.is_empty() {
        "已完成独立代码初判。".to_owned()
    } else if c.is_empty() {
        p.to_owned()
    } else {
        format!("{p}\n\n关键风险：{c}")
    }
}

fn format_decision_packet_summary(room: &DiscussionRoom, packet: &DecisionPacket) -> String {
    let mut out = format!(
        "### 讨论结论（`{}`）\n\n{}\n",
        room.id, packet.summary_md
    );
    if !packet.consensus.is_empty() {
        out.push_str("\n**达成共识**\n");
        for c in &packet.consensus {
            out.push_str(&format!("- {c}\n"));
        }
    }
    if !packet.rejected_pitfalls.is_empty() {
        out.push_str("\n**排除风险**\n");
        for p in &packet.rejected_pitfalls {
            out.push_str(&format!("- {p}\n"));
        }
    }
    if !packet.open_tradeoffs.is_empty() {
        out.push_str("\n**待你拍板的权衡**\n");
        for t in &packet.open_tradeoffs {
            out.push_str(&format!("- {}\n", t.question));
        }
    }
    if !packet.evidence_anchors.is_empty() {
        out.push_str(&format!(
            "\n**代码证据**：{}\n",
            packet
                .evidence_anchors
                .iter()
                .map(|a| format!("`{a}`"))
                .collect::<Vec<_>>()
                .join(" · ")
        ));
    }
    out
}

fn filter_verified_anchors(explicit: &[String], text: &str, cwd: &Path) -> Vec<String> {
    let mut out = Vec::new();
    let mut seen = HashSet::new();
    for raw in explicit {
        if let Some((path_part, line_part)) = raw.rsplit_once(':')
            && line_part.parse::<u32>().is_ok()
            && cwd.join(path_part).is_file()
            && seen.insert(raw.clone())
        {
            out.push(raw.clone());
        }
    }
    for a in extract_file_line_anchors(text, cwd) {
        let formatted = match a.line {
            Some(ln) => format!("{}:{ln}", a.path),
            None => a.path,
        };
        if seen.insert(formatted.clone()) {
            out.push(formatted);
        }
    }
    out
}

fn parse_json_loose<T: serde::de::DeserializeOwned>(raw: &str) -> Option<T> {
    let trimmed = raw.trim();
    let stripped = trimmed
        .strip_prefix("```json")
        .or_else(|| trimmed.strip_prefix("```"))
        .and_then(|s| s.strip_suffix("```"))
        .unwrap_or(trimmed)
        .trim();
    if let Ok(v) = serde_json::from_str::<T>(stripped) {
        return Some(v);
    }
    let start = stripped.find('{')?;
    let end = stripped.rfind('}')?;
    if end > start {
        serde_json::from_str::<T>(&stripped[start..=end]).ok()
    } else {
        None
    }
}

fn merge_cancel_receivers(
    mut a: watch::Receiver<bool>,
    mut b: watch::Receiver<bool>,
) -> watch::Receiver<bool> {
    let initial = *a.borrow() || *b.borrow();
    let (tx, rx) = watch::channel(initial);
    if !initial {
        tokio::spawn(async move {
            tokio::select! {
                _ = async { while a.changed().await.is_ok() { if *a.borrow() { break; } } } => {
                    let _ = tx.send(true);
                }
                _ = async { while b.changed().await.is_ok() { if *b.borrow() { break; } } } => {
                    let _ = tx.send(true);
                }
                _ = tx.closed() => {}
            }
        });
    }
    rx
}
