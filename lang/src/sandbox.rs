//! Build isolation via Linux namespaces (spec §3.7): build steps run under
//! `unshare --user --map-root-user --mount --pid --fork`, giving each step a
//! private mount and pid namespace with the caller mapped to root inside an
//! unprivileged user namespace. The host filesystem is remounted read-only
//! except the package build tree; private tmpfs mounts provide /tmp and /var/tmp.
//! Steps run in an empty network namespace
//! (sources are fetched before any step runs); a recipe may opt out of the
//! network with `[build] network = true`.
//!
//! Builds fail closed when namespaces are unavailable. For trusted, local
//! development only, LANG_ALLOW_UNSANDBOXED=1 explicitly enables the fallback.
//! Root is never required.

use std::process::Command;
use std::sync::OnceLock;

const UNSHARE_ARGS: [&str; 6] = [
    "--user",
    "--map-root-user",
    "--mount",
    "--pid",
    "--fork",
    "--mount-proc",
];

fn available() -> bool {
    static AVAILABLE: OnceLock<bool> = OnceLock::new();
    *AVAILABLE.get_or_init(|| {
        let ok = Command::new("unshare")
            .args(UNSHARE_ARGS)
            .arg("true")
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .status()
            .map(|s| s.success())
            .unwrap_or(false);
        ok
    })
}

/// Runs inside a private mount namespace with a read-only target root, a
/// writable build tree and private temporary filesystems.
const JAIL: &str = r#"
set -e
root=$1; rw=$2; work=$3; step=$4; network=$5
resolver=
if [ "$network" = yes ]; then
    resolver=$(readlink -f /etc/resolv.conf 2>/dev/null || true)
    case "$resolver" in
        /run/*) resolver_config=$(cat /etc/resolv.conf) ;;
        *) resolver= ;;
    esac
fi
mount --make-rprivate /
mount -t tmpfs -o nosuid,nodev,noexec,mode=755,size=32M tmpfs /run
if [ -n "$resolver" ]; then
    mkdir -p "${resolver%/*}"
    printf '%s\n' "$resolver_config" > "$resolver"
fi
mkdir -p /run/lang-root /run/lang-build
mount --bind "$root" /run/lang-root
mount --bind "$rw" /run/lang-build
mount -o remount,bind,ro /run/lang-root
# Cover the inherited proc tree with a new read-only mount for this PID namespace.
mount -t proc -o ro,nosuid,nodev,noexec proc /proc
mount -t tmpfs -o nosuid,nodev,noexec,mode=1777,size=512M tmpfs /tmp
mount -t tmpfs -o nosuid,nodev,noexec,mode=1777,size=512M tmpfs /var/tmp
# The new mounts cover any inherited descendants of these paths.
while read -r _ _ _ _ mp opts _; do
    case "$mp" in /tmp|/tmp/*|/var/tmp|/var/tmp/*|/run|/run/*|/proc|/proc/*) continue;; esac
    case ",$opts," in *,rw,*) ;; *) continue;; esac
    mount -o remount,bind,ro "$(printf '%b' "$mp")" 2>/dev/null || true
done < /proc/self/mountinfo
# Verify effective flags before running the recipe.
while read -r _ _ _ _ mp opts _; do
    case "$mp" in /tmp|/tmp/*|/var/tmp|/var/tmp/*|/run|/run/*|/proc|/proc/*) continue;; esac
    case ",$opts," in
        *,rw,*) printf 'build sandbox: writable mount remains at %s\n' "$mp" >&2; exit 1 ;;
    esac
done < /proc/self/mountinfo
cd "/run/lang-build/$work"
ulimit -c 0
ulimit -Sn 4096 2>/dev/null || true
exec sh -c "$step"
"#;

/// The command used to run a build step: wrapped in `unshare` when sandboxing
/// is available (read-only host, writable `rw` build dir, no network unless the
/// recipe sets `network = true`), a plain `sh -c` otherwise.
pub fn command(
    step: &str,
    root: &std::path::Path,
    rw: &std::path::Path,
    cwd: &std::path::Path,
    network: bool,
) -> Command {
    if available() {
        let work = cwd.strip_prefix(rw).unwrap_or(std::path::Path::new(""));
        let mut cmd = Command::new("unshare");
        cmd.args(UNSHARE_ARGS);
        if !network {
            cmd.arg("--net");
        }
        cmd.current_dir("/")
            .args(["sh", "-c", JAIL, "sh"])
            .arg(root)
            .arg(rw)
            .arg(work)
            .arg(step)
            .arg(if network { "yes" } else { "no" });
        cmd
    } else {
        let mut cmd = Command::new("sh");
        cmd.arg("-c").arg(step).current_dir(cwd);
        cmd
    }
}

pub fn isolation_enabled() -> bool {
    available()
}

pub fn ensure_available() -> anyhow::Result<()> {
    let allow_unsandboxed = std::env::var("LANG_ALLOW_UNSANDBOXED").as_deref() == Ok("1");
    if available() || allow_unsandboxed {
        static RESOURCE_WARNING: OnceLock<()> = OnceLock::new();
        RESOURCE_WARNING.get_or_init(|| {
            eprintln!("warning: this build host has no configured per-build cgroup quotas; JOBS is heuristic and tmpfs/ulimit caps still apply")
        });
        if !available() {
            eprintln!("warning: LANG_ALLOW_UNSANDBOXED=1: executing trusted build steps without isolation");
        }
        Ok(())
    } else {
        anyhow::bail!("build sandbox unavailable; enable unprivileged user namespaces or set LANG_ALLOW_UNSANDBOXED=1 only for trusted local development")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(step: &str, root: &std::path::Path, rw: &std::path::Path) -> (bool, String) {
        let o = command(step, root, rw, rw, false).output().unwrap();
        (
            o.status.success(),
            format!(
                "{}{}",
                String::from_utf8_lossy(&o.stdout),
                String::from_utf8_lossy(&o.stderr)
            ),
        )
    }

    #[test]
    fn jail_allows_only_the_build_dir_and_has_no_network() {
        if !available() {
            assert!(
                std::env::var_os("CI").is_none(),
                "build namespaces are required in CI"
            );
            eprintln!("user namespaces unavailable: skipping");
            return;
        }
        let base = std::env::temp_dir().join(format!("lang-jail-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let (root, rw) = (base.join("root"), base.join("root/build"));
        std::fs::create_dir_all(&rw).unwrap();
        let home = std::env::var("HOME").unwrap();
        let probe = format!("{home}/.lang-jail-probe");
        assert!(
            run("touch ./ok", &root, &rw).0,
            "build dir must be writable"
        );
        assert!(
            !run(&format!("touch '{probe}'"), &root, &rw).0,
            "$HOME must be read-only"
        );
        assert!(!std::path::Path::new(&probe).exists());
        assert!(
            !run("touch /run/lang-root/escape", &root, &rw).0,
            "the target root must be read-only"
        );
        let (_, net) = run("cat /proc/net/dev", &root, &rw);
        let ifaces: Vec<&str> = net
            .lines()
            .skip(2)
            .map(|l| l.split(':').next().unwrap().trim())
            .collect();
        assert_eq!(
            ifaces,
            vec!["lo"],
            "only loopback in the empty network namespace"
        );
        std::fs::remove_dir_all(&base).unwrap();
    }

    /// Host temporary storage, including submounts made by another process,
    /// must not be visible inside a build's private /tmp.
    #[test]
    fn jail_hides_host_tmp_and_foreign_submounts() {
        if !available() {
            assert!(
                std::env::var_os("CI").is_none(),
                "build namespaces are required in CI"
            );
            eprintln!("user namespaces unavailable: skipping");
            return;
        }
        let base = std::env::temp_dir().join(format!("lang-jail-sub-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let (root, rw, sub) = (base.join("root"), base.join("root/build"), base.join("sub"));
        std::fs::create_dir_all(&rw).unwrap();
        std::fs::create_dir_all(&sub).unwrap();
        let inner = command(
            "test ! -e /tmp/sub/marker && test \"$(stat -f -c %T /tmp)\" = tmpfs && test \"$(stat -f -c %T /var/tmp)\" = tmpfs && echo jailed > ./probe && cat ./probe",
            &root,
            &rw,
            &rw,
            false,
        );
        let mut outer = Command::new("unshare");
        outer
            .args([
                "--user",
                "--map-root-user",
                "--mount",
                "sh",
                "-c",
                "mount -t tmpfs tmpfs \"$1\" && echo secret > \"$1/marker\" && shift && exec \"$@\"",
                "sh",
            ])
            .arg(&sub);
        outer
            .arg(inner.get_program())
            .args(inner.get_args())
            .current_dir(&rw);
        let o = outer.output().unwrap();
        let _ = std::fs::remove_dir_all(&base);
        assert!(
            o.status.success(),
            "jail failed next to a foreign submount: {}",
            String::from_utf8_lossy(&o.stderr)
        );
        assert!(String::from_utf8_lossy(&o.stdout).contains("jailed"));
    }
}
