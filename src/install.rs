use anyhow::{Context, Result, ensure};
use std::{
    env, fs,
    io::{self, Write},
    process::Command,
};

pub fn update() -> Result<()> {
    let status = Command::new("sh")
        .args(["-c", include_str!("../install.sh")])
        .status()
        .context("Cannot start the installer")?;
    ensure!(status.success(), "Update failed.");
    Ok(())
}

pub fn uninstall() -> Result<()> {
    let path = env::home_dir()
        .context("Missing home directory")?
        .join(".local/bin/codex-acc");
    ensure!(
        path.canonicalize()? == env::current_exe()?.canonicalize()?,
        "Only the running installation in ~/.local/bin can be removed."
    );
    print!("Remove {} and keep all accounts? [y/N] ", path.display());
    io::stdout().flush()?;
    let mut reply = String::new();
    io::stdin().read_line(&mut reply)?;
    if matches!(reply.trim().to_ascii_lowercase().as_str(), "y" | "yes") {
        fs::remove_file(path)?;
        println!("Removed codex-acc. Your accounts are unchanged.");
    }
    Ok(())
}
