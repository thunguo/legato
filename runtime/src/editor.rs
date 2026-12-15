//! Open only known, installed tools. Never pass a shell string or trust a
//! path from a model. IDE coordinates are one based.
use crate::workspace;
use anyhow::{Context, Result, ensure};
use serde_json::{Value, json};
use std::{
    path::{Path, PathBuf},
    process::{Command, Stdio},
};

fn installed() -> Vec<(&'static str, PathBuf)> {
    let mut found = vec![];
    let mut dirs = vec![PathBuf::from("/Applications")];
    if let Some(home) = std::env::var_os("HOME") {
        dirs.push(PathBuf::from(home).join("Applications"));
    }
    for (name, binary) in [
        (
            "VS Code",
            "Visual Studio Code.app/Contents/Resources/app/bin/code",
        ),
        ("Zed", "Zed.app/Contents/MacOS/cli"),
        ("IntelliJ IDEA", "IntelliJ IDEA.app/Contents/MacOS/idea"),
        ("WebStorm", "WebStorm.app/Contents/MacOS/webstorm"),
        ("PyCharm", "PyCharm.app/Contents/MacOS/pycharm"),
        ("GoLand", "GoLand.app/Contents/MacOS/goland"),
        ("RustRover", "RustRover.app/Contents/MacOS/rustrover"),
        ("CLion", "CLion.app/Contents/MacOS/clion"),
        ("Rider", "Rider.app/Contents/MacOS/rider"),
        ("PhpStorm", "PhpStorm.app/Contents/MacOS/phpstorm"),
    ] {
        if let Some(path) = dirs
            .iter()
            .map(|dir| dir.join(binary))
            .find(|f| f.is_file())
        {
            found.push((name, path));
        }
    }
    found
}
fn arguments(name: &str, path: &Path, n: u64) -> Vec<String> {
    let name_of_file = path.to_string_lossy().to_string();
    let at = format!("{name_of_file}:{n}:1");
    match name {
        "VS Code" => vec!["--goto".into(), at],
        "Zed" => vec![at],
        _ => vec!["--line".into(), n.to_string(), name_of_file],
    }
}
pub fn open(root: &Path, v: &Value) -> Result<Value> {
    let apps = installed();
    if v["app"].is_null() {
        return Ok(json!(apps.iter().map(|(name, _)| name).collect::<Vec<_>>()));
    }
    let (name, bin) = apps
        .into_iter()
        .find(|(n, _)| v["app"] == *n)
        .context("未找到所选编辑器")?;
    let file = v["path"].as_str().context("缺少文件路径")?;
    let path = workspace::validate(root, file)?;
    let body = workspace::read(root, file)?;
    let n = v["line"].as_u64().context("缺少行号")?;
    ensure!(
        n > 0 && n <= body.split('\n').count() as u64 && v["before"] == body,
        "磁盘版本已变化，请重新载入后定位"
    );
    let mut cmd = Command::new(bin);
    cmd.args(arguments(name, &path, n));
    let mut child = cmd
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()?;
    std::thread::spawn(move || {
        let _ = child.wait();
    });
    Ok(json!(true))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn relative_locations_are_not_passed_as_shell_commands() {
        let path = Path::new("/tmp/工程 docs/a b.ts");
        assert_eq!(
            arguments("VS Code", path, 8),
            ["--goto", "/tmp/工程 docs/a b.ts:8:1"]
        );
        assert_eq!(arguments("Zed", path, 8), ["/tmp/工程 docs/a b.ts:8:1"]);
        assert_eq!(
            arguments("WebStorm", path, 8),
            ["--line", "8", "/tmp/工程 docs/a b.ts"]
        );
    }
}
