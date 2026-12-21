import { Button as ActionButton, Field, FieldLabel, Input } from "nsh-longbridge";
import { InsetGroup, PageHeading } from "./surfaces";
import { AgentChecks, AgentRow, Quiet } from "./agentChecks";
import { View, Text, signal, computed, untracked } from "nsh";
import type { CustomAcpHarnessSpec } from "./generated/protocol.ts";

import { type Client } from "./client";
import { tr } from "./i18n/index.ts";
import {
  v2CustomAcpDelete,
  v2CustomAcpList,
  v2CustomAcpUpsert,
  v2ProbeAgents,
} from "./v2Bridge";
import { Icon, muted, row, text, theme as t } from "./common";
import { radii } from "./design";

type Props = { c: Client };

function Agents(p: Props) {
  const selected = signal("");
  const agent = computed(() => p.c.data().hub.find((a) => a.id === selected()));
  return (
    <If when={agent()} else={<AgentList c={p.c} open={(id) => selected.set(id)} />}>
      {(a) => <AgentChecks c={p.c} agent={a()} back={() => selected.set("")} />}
    </If>
  );
}

function AgentList(p: Props & { open: (id: string) => void }) {
  const { c } = p;
  const width = signal(640);
  const readyCount = computed(() => c.data().hub.filter((a) => a.state === "ready").length);
  const customSpecs = signal<CustomAcpHarnessSpec[]>([]);
  const showAddAcp = signal(false);
  const acpId = signal("");
  const acpName = signal("");
  const acpBin = signal("");
  const acpArgs = signal("acp");
  const acpBusy = signal(false);
  const acpErr = signal("");

  async function loadCustomAcp() {
    try {
      const specs = await v2CustomAcpList();
      customSpecs.set(specs);
    } catch {
      customSpecs.set([]);
    }
  }

  untracked(() => {
    void loadCustomAcp();
  });

  async function saveCustomAcp() {
    const rawId = acpId().trim().toLowerCase().replace(/[^a-z0-9_-]+/g, "-");
    const displayName = acpName().trim() || rawId;
    const binary = acpBin().trim();
    if (!rawId || !binary) {
      acpErr.set(tr("请填写唯一 ID 与可执行命令路径", "Enter a unique ID and CLI binary"));
      return;
    }
    acpBusy.set(true);
    acpErr.set("");
    try {
      await v2CustomAcpUpsert({
        id: rawId.startsWith("acp-") ? rawId : `acp-${rawId}`,
        display_name: displayName,
        binary,
        args: acpArgs().trim().split(/\s+/).filter(Boolean),
        env: {},
        default_model: null,
        models: [],
        reads_agents_md_natively: false,
        enabled: true,
      });
      acpId.set("");
      acpName.set("");
      acpBin.set("");
      acpArgs.set("acp");
      showAddAcp.set(false);
      await loadCustomAcp();
      await v2ProbeAgents();
      c.refresh(true);
    } catch (e) {
      acpErr.set((e as Error).message);
    } finally {
      acpBusy.set(false);
    }
  }

  async function removeCustomAcp(id: string) {
    acpBusy.set(true);
    try {
      await v2CustomAcpDelete(id);
      await loadCustomAcp();
      await v2ProbeAgents();
      c.refresh(true);
    } catch (e) {
      acpErr.set((e as Error).message);
    } finally {
      acpBusy.set(false);
    }
  }

  return (
    <View style={{ gap: 20 }} onLayout={(e) => width.set(e.bounds.size.width)}>
      <View style={{ ...row, gap: 8, flexWrap: "wrap", alignItems: "flex-start" }}>
        <View style={{ flex: 1, minWidth: 160 }}>
          <PageHeading
            title={tr("本机执行者", "Ensemble Roster")}
            subtitle={tr(
              `${readyCount()}/${c.data().hub.length} 个执行者已就绪 · 进程级注入，绝不修改本机 CLI 全局配置`,
              `${readyCount()}/${c.data().hub.length} ready · Per-process injection with zero global CLI mutation`,
            )}
          />
        </View>
        <Quiet
          id="refresh-agents"
          label={tr("重新检测", "Re-probe")}
          icon="rotate_ccw"
          action={() => void v2ProbeAgents().then(() => c.refresh(true))}
        />
      </View>

      <InsetGroup>
        <Each of={c.data().hub} key={(a) => a.id}>
          {(a, idx) => (
            <View style={{ borderTopWidth: idx() > 0 ? 1 : 0, borderColor: t().line }}>
              <AgentRow agent={a()} width={width()} open={() => p.open(a().id)} />
            </View>
          )}
        </Each>
      </InsetGroup>

      {/* Custom ACP CLI Registration (Goose / Auggie / Any ACP Agent) */}
      <View style={{ gap: 10 }}>
        <View style={{ ...row, gap: 8, alignItems: "center" }}>
          <View style={{ flex: 1, gap: 2 }}>
            <Text style={text(14, 600)}>{tr("自定义 ACP 执行者", "Custom ACP Harnesses")}</Text>
            <Text style={muted(12)}>
              {tr(
                "接入任意遵循 Agent Client Protocol 的本机 CLI（如 goose、auggie），享受统一暖进程池与权限审批。",
                "Register any local ACP-compatible CLI (e.g. goose, auggie) with warm process pooling and unified Inbox approvals.",
              )}
            </Text>
          </View>
          <ActionButton
            variant="outline"
            size="sm"
            testID="custom-acp-add-toggle"
            onPress={() => showAddAcp.update((v) => !v)}
          >
            {showAddAcp() ? tr("取消", "Cancel") : tr("添加 ACP 工具", "Add ACP CLI")}
          </ActionButton>
        </View>

        <If when={showAddAcp()}>
          <View
            testID="custom-acp-form"
            style={{
              gap: 12,
              padding: 14,
              borderRadius: radii.sheet,
              borderWidth: 1,
              borderColor: t().line,
              backgroundColor: t().raised,
            }}
          >
            <View style={{ ...row, gap: 10, flexWrap: "wrap" }}>
              <View style={{ flex: 1, minWidth: 140 }}>
                <Field>
                  <FieldLabel><Text>{tr("唯一标识 ID", "Harness ID")}</Text></FieldLabel>
                  <Input
                    size="md"
                    cleanable={false}
                    testID="custom-acp-id"
                    accessibilityLabel={tr("唯一标识 ID", "Harness ID")}
                    value={acpId()}
                    placeholder="goose"
                    autoCorrect={false}
                    onChange={(e) => acpId.set(e.value)}
                  />
                </Field>
              </View>
              <View style={{ flex: 1, minWidth: 140 }}>
                <Field>
                  <FieldLabel><Text>{tr("显示名称", "Display Name")}</Text></FieldLabel>
                  <Input
                    size="md"
                    cleanable={false}
                    testID="custom-acp-name"
                    accessibilityLabel={tr("显示名称", "Display Name")}
                    value={acpName()}
                    placeholder="Goose ACP"
                    onChange={(e) => acpName.set(e.value)}
                  />
                </Field>
              </View>
            </View>
            <View style={{ ...row, gap: 10, flexWrap: "wrap" }}>
              <View style={{ flex: 1, minWidth: 160 }}>
                <Field>
                  <FieldLabel><Text>{tr("CLI 命令 / 路径", "Binary / Path")}</Text></FieldLabel>
                  <Input
                    size="md"
                    cleanable={false}
                    testID="custom-acp-bin"
                    accessibilityLabel={tr("CLI 命令", "Binary")}
                    value={acpBin()}
                    placeholder="goose"
                    autoCorrect={false}
                    onChange={(e) => acpBin.set(e.value)}
                  />
                </Field>
              </View>
              <View style={{ flex: 1, minWidth: 140 }}>
                <Field>
                  <FieldLabel><Text>{tr("ACP 启动参数", "ACP Launch Args")}</Text></FieldLabel>
                  <Input
                    size="md"
                    cleanable={false}
                    testID="custom-acp-args"
                    accessibilityLabel={tr("ACP 启动参数", "ACP Args")}
                    value={acpArgs()}
                    placeholder="acp"
                    autoCorrect={false}
                    onChange={(e) => acpArgs.set(e.value)}
                  />
                </Field>
              </View>
            </View>
            <If when={acpErr()}>
              <Text style={text(12, 500, t().danger)}>{acpErr()}</Text>
            </If>
            <View style={{ ...row, justifyContent: "flex-end", gap: 8 }}>
              <ActionButton
                variant="default"
                size="sm"
                testID="custom-acp-save"
                disabled={acpBusy()}
                loading={acpBusy()}
                onPress={() => void saveCustomAcp()}
              >
                {tr("保存并检测", "Save & Probe")}
              </ActionButton>
            </View>
          </View>
        </If>

        <If when={customSpecs().length > 0}>
          <InsetGroup>
            <Each of={customSpecs()} key={(sp) => sp.id}>
              {(sp, idx) => (
                <View
                  testID={"custom-acp-row-" + sp().id}
                  style={{
                    ...row,
                    gap: 10,
                    paddingHorizontal: 14,
                    paddingVertical: 11,
                    borderTopWidth: idx() > 0 ? 1 : 0,
                    borderColor: t().line,
                    alignItems: "center",
                  }}
                >
                  <Icon name="terminal" size={15} color={t().primary} />
                  <View style={{ flex: 1, minWidth: 0, gap: 2 }}>
                    <Text style={text(13, 560)}>{sp().display_name}</Text>
                    <Text style={{ ...muted(11.5), fontFamily: "Menlo", numberOfLines: 1 }}>
                      {[sp().binary, ...sp().args].join(" ")}
                    </Text>
                  </View>
                  <ActionButton
                    variant="ghost"
                    size="xs"
                    disabled={acpBusy()}
                    onPress={() => void removeCustomAcp(sp().id)}
                  >
                    <Text style={text(12, 500, t().danger)}>{tr("移除", "Remove")}</Text>
                  </ActionButton>
                </View>
              )}
            </Each>
          </InsetGroup>
        </If>
      </View>
    </View>
  );
}

export function HubSection(p: Props & { tab?: string }) {
  return <Agents c={p.c} />;
}
