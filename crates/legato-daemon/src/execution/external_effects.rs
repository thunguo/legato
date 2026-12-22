//! Ledger boundaries for Legato's Git/Forge APIs and explicit shell commands.
use legato_db::{EffectScope, ExternalOperation as Op, Store};
use legato_protocol::{ErrorCode, ExternalSideEffectStatus as Status, RpcError};

/// Run on the same blocking worker as the remote operation so cancellation of
/// the waiting RPC cannot lose the completion of an already dispatched push.
pub(crate) fn dispatch<T>(
    store: &Store,
    scope: EffectScope<'_>,
    op: Op<'_>,
    invoke: impl FnOnce(&str) -> Result<T, RpcError>,
) -> Result<T, RpcError> {
    let key = store.begin_external_side_effect(scope, op, None)?;
    let result = invoke(&key);
    let status = match &result {
        Ok(_) => Status::Completed,
        Err(err) if matches!(op, Op::ForgeRead) || err.code == ErrorCode::IoError => Status::Failed,
        // A failed push may have updated some refs, or lost its reply.
        Err(_) => Status::Unknown,
    };
    store.finish_external_side_effect(&key, status)?;
    result
}

fn classify(words: &[String]) -> Option<Op<'static>> {
    let (program, args) = words.split_first()?;
    let name = program.rsplit('/').next()?;
    let command = args.first()?.as_str();
    match name {
        "git" => {
            let mut args = args.iter();
            while let Some(arg) = args.next() {
                if matches!(arg.as_str(), "-C" | "-c" | "--git-dir" | "--work-tree") {
                    args.next();
                } else if !arg.starts_with('-') {
                    return (arg == "push" && !args.any(|a| a == "-n" || a == "--dry-run"))
                        .then_some(Op::GitPush);
                }
            }
            None
        }
        "gh" | "glab" if command == "api" => {
            let mut write = false;
            let mut method = None;
            let mut args = args[1..].iter();
            while let Some(arg) = args.next() {
                if matches!(arg.as_str(), "-X" | "--method") {
                    method = args.next().map(String::as_str);
                } else if let Some(m) = arg
                    .strip_prefix("--method=")
                    .or_else(|| arg.strip_prefix("-X"))
                {
                    method = Some(m);
                } else if arg.starts_with("-f")
                    || arg.starts_with("-F")
                    || arg.starts_with("--field")
                    || arg.starts_with("--raw-field")
                    || arg.starts_with("--input")
                {
                    write = true;
                }
            }
            if let Some(method) = method {
                write = !matches!(
                    method.to_ascii_uppercase().as_str(),
                    "GET" | "HEAD" | "OPTIONS"
                );
            }
            Some(if write { Op::ForgeWrite } else { Op::ForgeRead })
        }
        "gh" | "glab" => match args.get(1)?.as_str() {
            "create" | "edit" | "delete" | "close" | "reopen" | "comment" | "merge" | "review"
            | "approve" | "publish" | "upload" | "ready" | "rerun" | "cancel" | "run" => {
                Some(Op::ForgeWrite)
            }
            "list" | "view" | "diff" | "checks" | "status" => Some(Op::ForgeRead),
            _ => None,
        },
        _ => None,
    }
}

pub(crate) struct CommandEffects {
    keys: Vec<String>,
    compound: bool,
}

impl CommandEffects {
    /// Track explicit commands only. Do not interpret variables, evaluate shell
    /// expressions or persist command text. For chains a single exit code cannot
    /// establish which operations ran, so retain them as uncertain.
    pub(crate) fn reserve(
        store: &Store,
        scope: EffectScope<'_>,
        command: &mut String,
    ) -> legato_db::DbResult<Self> {
        let mut keys = Vec::new();
        let mut start = 0;
        let mut quote = None;
        let mut escaped = false;
        let mut ranges = Vec::new();
        for (index, ch) in command.char_indices() {
            if escaped {
                escaped = false;
                continue;
            }
            if ch == '\\' && quote != Some('\'') {
                escaped = true;
                continue;
            }
            if let Some(q) = quote {
                if ch == q {
                    quote = None;
                }
            } else if matches!(ch, '\'' | '"') {
                quote = Some(ch);
            } else if matches!(ch, ';' | '&' | '|' | '\n') {
                ranges.push(start..index);
                start = index + 1;
            }
        }
        ranges.push(start..command.len());
        let compound = ranges.len() > 1;
        for range in ranges {
            let segment = command[range].trim();
            let Ok(words) = shell_words::split(segment) else {
                continue;
            };
            let Some(op) = classify(&words) else { continue };
            let key = store.begin_external_side_effect(scope, op, None)?;
            // Inject only into an unambiguous literal command. The key is a
            // single shell-quoted argument, never a replacement for user input.
            if !compound {
                let header = shell_words::quote(&format!("Idempotency-Key: {key}")).into_owned();
                if matches!(op, Op::GitPush) && segment.starts_with("git ") {
                    let config =
                        shell_words::quote(&format!("http.extraHeader=Idempotency-Key: {key}"))
                            .into_owned();
                    *command = format!("git -c {config} {}", &segment[4..]);
                } else if matches!(op, Op::ForgeWrite)
                    && (segment.starts_with("gh api ") || segment.starts_with("glab api "))
                    && !segment.to_ascii_lowercase().contains("idempotency-key:")
                {
                    *command = format!("{segment} -H {header}");
                }
            }
            keys.push(key);
        }
        Ok(Self { keys, compound })
    }

    pub(crate) fn finish(self, store: &Store, success: Option<bool>) -> legato_db::DbResult<()> {
        let status = match success {
            None => Status::Failed,
            Some(true) if !self.compound => Status::Completed,
            Some(_) => Status::Unknown,
        };
        for key in self.keys {
            store.finish_external_side_effect(&key, status)?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod p4_effects_commands;
