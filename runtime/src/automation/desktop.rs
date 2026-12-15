use super::*;
use std::{fs, process::Command};

fn label(home: &Path) -> String {
    let (_, id) = crate::spaces::base(home);
    if id == "default" {
        "com.legato.app.runtime".to_owned()
    } else {
        format!("com.legato.app.runtime.{id}")
    }
}
fn agent(home: &Path) -> Option<PathBuf> {
    std::env::var_os("HOME").map(|p| {
        PathBuf::from(p)
            .join("Library/LaunchAgents")
            .join(format!("{}.plist", label(home)))
    })
}
pub(super) fn login_active(home: &Path) -> bool {
    cfg!(target_os = "macos") && agent(home).is_some_and(|p| p.is_file())
}
pub(super) fn login(home: &Path, on: bool) -> Result<()> {
    ensure!(cfg!(target_os = "macos"), "仅 macOS 支持登录时启动");
    ensure!(
        crate::spaces::base(home).0 == crate::default_home()?.canonicalize()?
            && std::env::var_os("LEGATO_HOME").is_none(),
        "隔离资料库不可修改系统登录项"
    );
    let file = agent(home).context("没有用户目录")?;
    let bin = crate::client::binary()?;
    ensure!(
        bin.parent().is_some_and(|p| p.ends_with("Contents/MacOS")),
        "请使用打包的 Legato"
    );
    if file.exists() {
        ensure!(
            fs::read_to_string(&file)?.contains("<!-- Legato Runtime -->"),
            "已有其他配置，请检查登录项"
        );
        if !on {
            fs::remove_file(file)?;
            return Ok(());
        }
    }
    if !on {
        return Ok(());
    }
    let escape = |p: &Path| {
        p.to_string_lossy()
            .replace('&', "&amp;")
            .replace('<', "&lt;")
            .replace('>', "&gt;")
    };
    let data = format!(
        r#"<?xml version="1.0" encoding="UTF-8"?>
<!-- Legato Runtime -->
<plist version="1.0"><dict><key>Label</key><string>{}</string>
<key>ProgramArguments</key><array><string>{}</string><string>--home</string><string>{}</string><string>serve</string></array>
<key>RunAtLoad</key><true/><key>ProcessType</key><string>Background</string>
</dict></plist>"#,
        label(home),
        escape(&bin),
        escape(home)
    );
    let parent = file.parent().unwrap();
    fs::create_dir_all(parent)?;
    let tmp = tempfile::NamedTempFile::new_in(parent)?;
    fs::write(tmp.path(), data)?;
    tmp.persist(&file)?;
    Ok(())
}
fn helper() -> Result<PathBuf> {
    let bin = crate::client::binary()?;
    let path = bin
        .parent()
        .context("缺少客户端目录")?
        .join("../Helpers/Legato Notify.app/Contents/MacOS/LegatoNotify");
    ensure!(path.is_file(), "请使用内置通知服务的 macOS 安装包");
    Ok(path)
}
pub(super) fn permission() -> Result<()> {
    let out = Command::new(helper()?).arg("permission").output()?;
    ensure!(
        out.status.success(),
        "系统通知未获授权，请在 macOS 通知设置中允许 Legato Notify"
    );
    Ok(())
}
pub(crate) fn opened(home: &Path) -> Option<String> {
    if !cfg!(target_os = "macos")
        || crate::spaces::base(home).0 != crate::default_home().ok()?.canonicalize().ok()?
        || std::env::var_os("LEGATO_HOME").is_some()
    {
        return None;
    }
    let path = crate::spaces::base(home).0.join("notification-target");
    let value = fs::read_to_string(&path).ok()?;
    fs::remove_file(path).ok()?;
    Some(value)
}
pub(super) fn deliver(db: &Connection) -> Result<()> {
    if !db.query_row("SELECT notify FROM auto_settings", [], |r| {
        r.get::<_, bool>(0)
    })? {
        return Ok(());
    }
    let mut todo = rows(
        db,
        "SELECT json_quote('run:'||session) FROM notifications WHERE seen=0 AND session IS NOT NULL AND created>=unixepoch()-86400 AND tag LIKE 'run-%' AND 'run:'||session NOT IN (SELECT target FROM auto_delivered) ORDER BY id DESC LIMIT 5",
        [],
    )?;
    for row in rows(
        db,
        "SELECT json_object('tag','inbox:'||session) FROM (SELECT session FROM auto_runs WHERE state='waiting' UNION SELECT owner AS session FROM reviews WHERE state='decision') WHERE 'inbox:'||session NOT IN (SELECT target FROM auto_delivered)",
        [],
    )? {
        todo.push(row["tag"].clone())
    }
    for entry in todo {
        let target = s(&entry);
        if db.execute("INSERT OR IGNORE INTO auto_delivered VALUES(?)", [target])? == 1 {
            let home = crate::spaces::home(db)?;
            let space = crate::spaces::base(&home).1;
            let mut child = Command::new(helper()?)
                .arg(format!("{target}:{space}"))
                .spawn()?;
            std::thread::spawn(move || {
                let _ = child.wait();
            });
        }
    }
    Ok(())
}
