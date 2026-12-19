mod chat;
use anyhow::{Context, Result, bail, ensure};
use db::Store;
use legato_runtime::{adapter, db, default_home, service};
use serde_json::{Value, json};
use std::{
    env,
    io::{self, Read},
    path::{Path, PathBuf},
};
use uuid::Uuid;

const USAGE: &str = r#"Legato Runtime · 本机会话
  legato-runtime [--home 目录] <命令>
  doctor                                 检查工具路径，无需登录
  models codex|claude                    查询本机模型与推理档位
  cite <JSON|->                           引用快照与变化
  review <JSON|->                         持续审查与决策
  mission <JSON|->                        委派、决定与自主执行
  goal <JSON|->                           会话任务、关联轮次和工作流
  outcome <JSON|->                        多方审查、标准和验证依据
  changes <JSON|->                        本轮文件差异、命令凭据和按块撤销
  continuity <JSON|->                     清单、队列和接管
  grants <JSON|->                         查看和撤销此项目或会话的命令授权
  desk <JSON|->                           工作空间、项目、分支和检查点
  new <标题> [工作目录]                   创建会话，默认使用独立空目录
  chat <会话ID> codex|claude             交互模式，需先启动 serve
  list | show <会话ID>                   查看会话、逐条原文及原生绑定
  send <会话ID> <执行者ID|auto> <消息|-> [--policy JSON] [--profile 配置名] [--key 标识] [--refs JSON] [--image 图片路径] [--queue|--stage] [--plan] [--exclude m:1,t:2,w:3] [--access read|ask|auto|full] [--model ID] [--effort 档位]
  steer <会话ID> <轮次ID> <文本|->        向正在执行的 Codex 补充指令
  hub <JSON|->                           管理执行者、扩展与自动路由
  auto <JSON|->                          自动化、规则历史与通知
  memory <JSON|-> | receipt <轮次ID>      记忆、上下文与实际交付记录
  flows <会话ID> | flow <JSON|->          查询或控制工作流和模板
  round <会话ID> <JSON|->                并行比较或协作讨论
  decisions | decide <轮次ID> <JSON|->    查看和处理候选或暂停的讨论
  serve | status | stop                  独立工作进程、查询、停止接收并等待完成
  once                                   处理一项任务后退出，与 serve 互斥
  events <任务ID> [上次事件ID]            读取增量事件
  live <会话ID> text [游标] | live <会话ID> tool
                                     当前文字增量，或最近一次工具调用
  inbox | answer <请求ID> <答案|->        待答问题，多项用 JSON 对象
  cancel <任务ID> | release <会话ID>     请求停止或恢复非预排队列
  reset <会话ID> codex|claude            解除本地绑定，保留会话原文
send 只入队，使用 serve 或 once 执行。实际派发会调用本机 Harness。
消息或答案为 - 时读取标准输入。数据目录可通过 LEGATO_HOME 指定。"#;

fn payload(value: &str) -> Result<String> {
    if value != "-" {
        return Ok(value.to_owned());
    }
    let mut text = String::new();
    io::stdin().read_to_string(&mut text)?;
    Ok(text)
}
fn run() -> Result<Option<Value>> {
    let mut args = env::args().skip(1).collect::<Vec<_>>();
    let home = if args.first().is_some_and(|v| v == "--home") {
        ensure!(args.len() >= 3, "请提供目录和命令");
        let path = PathBuf::from(&args[1]);
        args.drain(..2);
        Some(path)
    } else {
        None
    };
    let a = args.iter().map(String::as_str).collect::<Vec<_>>();
    if matches!(a.as_slice(), [] | ["help" | "--help" | "-h"]) {
        println!("{USAGE}");
        return Ok(None);
    }
    if a == ["doctor"] {
        let script = adapter::bridge().ok();
        let sdk = script.as_ref().and_then(|p| p.parent()).is_some_and(|d| {
            d.join("node_modules/@anthropic-ai/claude-agent-sdk/package.json")
                .is_file()
        });
        return Ok(Some(
            json!({"codex":adapter::executable("codex").ok(),"claude":adapter::executable("claude").ok(),
            "node":adapter::executable("node").ok(),"bridge":script,"sdk_installed":sdk,"auth":"unchecked"}),
        ));
    }
    let mut store = Store::open(&match home {
        Some(p) => p,
        None => default_home()?,
    })?;
    let result = match a.as_slice() {
        ["new", title] => store.create(title, None)?,
        ["new", title, path] => store.create(title, Some(Path::new(path)))?,
        ["chat", id, h] => {
            chat::chat(&mut store, id.parse()?, h)?;
            return Ok(None);
        }
        ["mission", raw] => {
            legato_runtime::mission::action(&mut store, &serde_json::from_str(&payload(raw)?)?)?
        }
        ["goal", raw] => {
            legato_runtime::objectives::action(&mut store, &serde_json::from_str(&payload(raw)?)?)?
        }
        ["outcome", raw] => {
            legato_runtime::outcomes::action(&mut store, &serde_json::from_str(&payload(raw)?)?)?
        }
        ["review", raw] => store.review(&serde_json::from_str(&payload(raw)?)?)?,
        ["cite", raw] => store.cite(&serde_json::from_str(&payload(raw)?)?)?,
        ["changes", raw] => {
            legato_runtime::changes::action(&mut store, &serde_json::from_str(&payload(raw)?)?)?
        }
        ["continuity", raw] => {
            legato_runtime::continuity::control(&mut store, &serde_json::from_str(&payload(raw)?)?)?
        }
        ["grants", raw] => {
            legato_runtime::execution::manage(&store, &serde_json::from_str(&payload(raw)?)?)?
        }
        ["desk", raw] => store.desk(&serde_json::from_str(&payload(raw)?)?)?,
        ["hub", raw] => store.hub(&serde_json::from_str(&payload(raw)?)?)?,
        ["auto", raw] => store.automation(&serde_json::from_str(&payload(raw)?)?)?,
        ["memory", raw] => store.memory(&serde_json::from_str(&payload(raw)?)?)?,
        ["receipt", id] => store.receipt(id.parse()?)?,
        ["flows", sid] => store.flows(sid.parse()?)?,
        ["flow", raw] => store.flow(&serde_json::from_str(&payload(raw)?)?)?,
        ["list"] => store.list()?,
        ["round", sid, options] => {
            store.launch_round(sid.parse()?, &serde_json::from_str(&payload(options)?)?)?
        }
        ["decide", id, options] => {
            store.round_action(id.parse()?, &serde_json::from_str(&payload(options)?)?)?
        }
        ["decisions"] => store.decisions()?,
        ["models", h] if !legato_runtime::hub::native(h) => {
            legato_runtime::hub::ready(&store.db, h)?["cap"]["models"].clone()
        }
        ["models", h] => legato_runtime::catalog::models(h, &store.home)?,
        ["show", id] => store.show(id.parse()?)?,
        ["steer", id, turn, text] => store.steer(id.parse()?, turn.parse()?, &payload(text)?)?,
        ["send", id, h, message, opts @ ..] => {
            let mut key = Uuid::new_v4().to_string();
            let mut queue = false;
            let mut options = json!({});
            let mut plan_mode = false;
            let mut it = opts.iter();
            while let Some(flag) = it.next() {
                match *flag {
                    "--key" => key = it.next().context("需要请求标识")?.to_string(),
                    "--queue" => queue = true,
                    "--stage" => {
                        queue = true;
                        options["staged"] = json!(true);
                    }
                    "--image" => {
                        let image =
                            store.attach_image(Path::new(it.next().context("请提供图片路径")?))?;
                        options
                            .as_object_mut()
                            .unwrap()
                            .entry("images")
                            .or_insert(json!([]))
                            .as_array_mut()
                            .unwrap()
                            .push(image);
                    }
                    "--policy" => {
                        options["policy"] =
                            serde_json::from_str(it.next().context("请提供调度策略")?)?
                    }
                    "--refs" => {
                        let refs: Value =
                            serde_json::from_str(it.next().context("请提供引用列表")?)?;
                        ensure!(refs.is_array(), "引用必须为数组");
                        options["refs"] = refs;
                    }
                    "--exclude" => {
                        options["exclude"] = json!(
                            it.next()
                                .context("需要排除项")?
                                .split(',')
                                .collect::<Vec<_>>()
                        )
                    }
                    "--access" | "--model" | "--effort" | "--profile" => {
                        options[&flag[2..]] = json!(it.next().context("需要选项值")?)
                    }
                    "--plan" => plan_mode = true,
                    _ => bail!("无法识别的选项 {flag}"),
                }
            }
            store.dispatch(
                id.parse()?,
                h,
                &payload(message)?,
                &key,
                queue,
                plan_mode,
                &options,
            )?
        }
        ["events", id] => store.events(id.parse()?, 0)?,
        ["events", id, after] => store.events(id.parse()?, after.parse()?)?,
        ["live", sid, "text"] => legato_runtime::live::text(&store.db, sid.parse()?, 0)?,
        ["live", sid, "text", after] => {
            legato_runtime::live::text(&store.db, sid.parse()?, after.parse()?)?
        }
        ["live", sid, "tool"] => legato_runtime::live::tool(&store.db, sid.parse()?)?,
        ["inbox"] => store.inbox()?,
        ["answer", id, value] => store.answer(id.parse()?, &payload(value)?)?,
        ["cancel", id] => store.cancel(id.parse()?)?,
        ["reset", sid, h] => store.reset(sid.parse()?, h)?,
        ["release", sid] => store.release(sid.parse()?)?,
        ["serve"] => {
            service::serve(&mut store)?;
            return Ok(None);
        }
        ["once"] => service::once(&mut store)?,
        ["status"] => service::status(&store, false)?,
        ["stop"] => service::status(&store, true)?,
        _ => bail!("命令或参数无效。请使用 --help"),
    };
    Ok(Some(result))
}
fn main() {
    match run() {
        Ok(Some(value)) => println!("{value}"),
        Ok(None) => (),
        Err(err) => {
            eprintln!("{}", json!({"error":format!("{err:#}")}));
            std::process::exit(1)
        }
    }
}
