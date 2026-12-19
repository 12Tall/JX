//! Linux self-update from the same manifest produced by tools/release.py.
use std::env;
use std::fs::{self, File, Permissions};
use std::io::{Read, Write};
use std::os::unix::fs::{DirBuilderExt, MetadataExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

const RELEASES: &str = "https://github.com/12Tall/JX/releases";
const CURRENT: &str = env!("CARGO_PKG_VERSION");
const USAGE: &str = "jx update [--check]\n  Install the latest stable Linux x86-64 release, jx-lsp and Bash completion.\n  --check  Report availability without installing anything.";
type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;

pub fn run(args: &[String]) -> std::result::Result<(), String> {
    let check_only = match args {
        [] => false,
        [flag] if flag == "--check" => true,
        [flag] if flag == "--help" || flag == "-h" => {
            println!("{USAGE}");
            return Ok(());
        }
        _ => return Err(USAGE.into()),
    };
    update(check_only).map_err(|err| format!("jx update: {err}"))
}

fn download(path: &str, limit: u64) -> Result<Vec<u8>> {
    // Disable curlrc, restrict redirects to HTTPS, and bound even chunked responses.
    let mut child = Command::new("curl")
        .args(["-q", "--fail", "--silent", "--show-error", "--location"])
        .args([
            "--proto",
            "=https",
            "--proto-redir",
            "=https",
            "--max-redirs",
            "5",
        ])
        .args(["--connect-timeout", "10", "--max-time", "120", "--"])
        .arg(format!("{RELEASES}/{path}"))
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .spawn()
        .map_err(|err| format!("cannot launch curl: {err}"))?;
    let mut data = Vec::new();
    let read = child
        .stdout
        .take()
        .unwrap()
        .take(limit + 1)
        .read_to_end(&mut data);
    let status = child.wait()?;
    if read? as u64 > limit {
        return Err(format!("{path} exceeds {limit} bytes").into());
    }
    if !status.success() {
        return Err(format!("download failed for {path} ({status})").into());
    }
    Ok(data)
}

fn version(text: &str) -> Result<[u64; 3]> {
    let mut parts = text.split('.');
    let mut numbers = [0_u64; 3];
    for n in &mut numbers {
        let part = parts.next().ok_or("incomplete version")?;
        *n = part.parse().map_err(|_| "invalid stable version")?;
        if n.to_string() != part {
            return Err("non-canonical version".into());
        }
    }
    if parts.next().is_some() {
        return Err("invalid stable version".into());
    }
    Ok(numbers)
}

struct Release<'a> {
    version: &'a str,
    asset: &'a str,
    sha256: &'a str,
}

fn parse_manifest(text: &str) -> Result<Release<'_>> {
    let mut found = None;
    for line in text.lines() {
        let (sha256, asset) = line.split_once("  ").ok_or("invalid SHA256SUMS entry")?;
        if sha256.len() != 64 || !sha256.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Err("invalid SHA256 digest".into());
        }
        if let Some(version) = asset
            .strip_prefix("jx-v")
            .and_then(|s| s.strip_suffix("-linux-x86_64-musl"))
        {
            if found.is_some() {
                return Err("ambiguous Linux release in SHA256SUMS".into());
            }
            found = Some(Release {
                version,
                asset,
                sha256,
            });
        }
    }
    found.ok_or_else(|| "no Linux x86-64 musl release in SHA256SUMS".into())
}

fn update(check_only: bool) -> Result<()> {
    let manifest = download("latest/download/SHA256SUMS", 64 * 1024)?;
    let release = parse_manifest(std::str::from_utf8(&manifest)?)?;
    let latest = release.version;
    if version(latest)? <= version(CURRENT)? {
        println!("jx {CURRENT} is up to date (latest stable: {latest})");
        if !check_only {
            install_lsp(&env::current_exe()?);
            report_completion(write_completion(crate::BASH_COMPLETIONS.as_bytes()));
        }
    } else if check_only {
        println!("Update available: jx {CURRENT} -> {latest}. Run 'jx update' to install.");
    } else {
        let target = env::current_exe()?;
        let dir = target.with_file_name(".jx-update");
        // Reserve private staging space on the same filesystem, never reuse an existing path.
        fs::DirBuilder::new()
            .mode(0o700)
            .create(&dir)
            .map_err(|err| format!("cannot create {}: {err}", dir.display()))?;
        let staged = dir.join("jx");
        let result = install(&release, &target, &staged);
        let _ = fs::remove_file(&staged);
        let _ = fs::remove_dir(&dir);
        result?;
    }
    Ok(())
}

// A relative link follows future atomic replacements. Never overwrite another
// program, even if the destination changes while the update is running.
fn install_lsp(target: &Path) {
    let Some(name) = target.file_name() else {
        return;
    };
    let link = target.with_file_name("jx-lsp");
    match std::os::unix::fs::symlink(name, &link) {
        Ok(()) => println!("Language server installed at {}", link.display()),
        Err(_) if fs::read_link(&link).is_ok_and(|p| p == Path::new(name)) => {}
        Err(err) => eprintln!(
            "Notice: skipping {} ({err}). Use 'jx lsp' instead.",
            link.display()
        ),
    }
}

fn report_completion(result: Result<Option<PathBuf>>) {
    match result {
        Ok(Some(path)) => {
            println!("Bash completion updated at {}", path.display());
            println!("Reload in this Bash session: source <(jx completions bash)");
        }
        Ok(None) => {}
        Err(err) => eprintln!("Notice: skipping Bash completion update: {err}"),
    }
}

fn write_completion(script: &[u8]) -> Result<Option<PathBuf>> {
    const HEADER: &[u8] = b"# Bash completion for jx\n";
    if !script.starts_with(HEADER) || !script.ends_with(b"complete -F _jx jx\n") {
        return Err("unexpected completion script".into());
    }
    let absolute = |var| {
        env::var_os(var)
            .map(PathBuf::from)
            .filter(|p| p.is_absolute())
    };
    let Some(data) =
        absolute("XDG_DATA_HOME").or_else(|| absolute("HOME").map(|p| p.join(".local/share")))
    else {
        return Ok(None);
    };
    let dir = data.join("bash-completion/completions");
    let path = dir.join("jx");
    fs::create_dir_all(&dir)?;
    match fs::symlink_metadata(&path) {
        Ok(meta) => {
            if !meta.is_file() || meta.len() > 1024 * 1024 {
                return Err("not a regular JX completion file".into());
            }
            let old = fs::read(&path)?;
            if old == script {
                return Ok(None);
            }
            if !old.starts_with(HEADER) {
                return Err("keeping custom Bash completion".into());
            }
        }
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => {}
        Err(err) => return Err(err.into()),
    }
    let tmp = dir.join(format!(".jx.{}", std::process::id()));
    let mut file = File::create_new(&tmp)?;
    if let Err(err) = file.write_all(script).and_then(|_| fs::rename(&tmp, &path)) {
        let _ = fs::remove_file(&tmp);
        return Err(err.into());
    }
    Ok(Some(path))
}

fn release_completion(staged: &Path) -> Result<Vec<u8>> {
    let output = Command::new(staged)
        .args(["completions", "bash"])
        .env_clear()
        .output()?;
    if !output.status.success() {
        return Err("new executable could not generate Bash completion".into());
    }
    Ok(output.stdout)
}

fn install(release: &Release<'_>, target: &Path, staged: &Path) -> Result<()> {
    // Pin the second request to the version in the manifest, not a moving 'latest'.
    let path = format!("download/v{}/{}", release.version, release.asset);
    let bytes = download(&path, 64 * 1024 * 1024)?;
    let mut file = File::create_new(staged)?;
    file.write_all(&bytes)?;
    let digest = Command::new("sha256sum")
        .stdin(File::open(staged)?)
        .output()
        .map_err(|err| format!("cannot launch sha256sum: {err}"))?;
    if !digest.status.success()
        || !String::from_utf8(digest.stdout)?
            .eq_ignore_ascii_case(&format!("{}  -\n", release.sha256))
    {
        return Err("SHA256 mismatch or checksum verification failed".into());
    }
    if !bytes.starts_with(b"\x7fELF\x02\x01") || bytes.get(18..20) != Some(&[62, 0]) {
        return Err("expected a Linux x86-64 ELF executable".into());
    }
    let running = fs::metadata("/proc/self/exe")?;
    file.set_permissions(Permissions::from_mode(running.mode() & 0o755))?;
    file.sync_all()?;
    drop(file);
    let probe = Command::new(staged).arg("--version").env_clear().output()?;
    if !probe.status.success() || probe.stdout != format!("jx {}\n", release.version).as_bytes() {
        return Err("downloaded executable failed version check".into());
    }
    // Generate from the verified release, not the old running executable.
    // A completion failure is advisory; publish nothing if the binary swap fails.
    let script = release_completion(staged);
    let current = fs::symlink_metadata(target)?;
    if (current.dev(), current.ino()) != (running.dev(), running.ino()) {
        return Err("installed executable changed during update".into());
    }
    fs::rename(staged, target)?;
    install_lsp(target);
    println!(
        "Updated jx {CURRENT} -> {} at {}",
        release.version,
        target.display()
    );
    report_completion(script.and_then(|bytes| write_completion(&bytes)));
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn version_comparison_is_numeric_and_stable_only() {
        assert!(version("1.10.0").unwrap() > version("1.9.99").unwrap());
        for invalid in [
            "v1.0.0",
            "1.2",
            "1.2.3.4",
            "1.0.01",
            "1.2.3-rc1",
            "1.0.0/path",
            "+1.2.3",
        ] {
            assert!(version(invalid).is_err(), "{invalid}");
        }
    }

    #[test]
    fn manifest_requires_one_binary_and_a_valid_digest() {
        let entry = format!("{}  jx-v1.2.3-linux-x86_64-musl", "a".repeat(64));
        assert!(parse_manifest(&format!("{entry}.tar.gz")).is_err());
        assert!(parse_manifest(&format!("{entry}\n{entry}")).is_err());
        assert!(parse_manifest(&entry[1..]).is_err());
        assert!(parse_manifest(&entry.replacen('a', "z", 1)).is_err());
        let manifest = format!("{entry}.tar.gz\n{entry}\n");
        assert_eq!(parse_manifest(&manifest).unwrap().version, "1.2.3");
    }
}
