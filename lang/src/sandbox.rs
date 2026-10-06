//! Build isolation via Linux namespaces (spec §3.7): build steps run under
//! `unshare --user --map-root-user --mount --pid --fork`, giving each step a
//! private mount and pid namespace with the caller mapped to root inside an
//! unprivileged user namespace. The host filesystem is remounted read-only
//! except the build dir and /tmp, and steps run in an empty network namespace
//! (sources are fetched before any step runs); a recipe may opt out of the
//! network with `[build] network = true`.
//!
//! If user namespaces are unavailable (e.g. hosts with
//! kernel.apparmor_restrict_unprivileged_userns=1, or kernels with
//! unprivileged userns disabled), the sandbox degrades to running steps
//! directly with a stderr warning. LANG_NO_SANDBOX=1 forces the fallback.
//! Root is never required.

use std::process::Command;
use std::sync::OnceLock;

const UNSHARE_ARGS: [&str; 5] = ["--user", "--map-root-user", "--mount", "--pid", "--fork"];

fn available() -> bool {
    static AVAILABLE: OnceLock<bool> = OnceLock::new();
    *AVAILABLE.get_or_init(|| {
        if std::env::var_os("LANG_NO_SANDBOX").is_some() {
            eprintln!("warning: LANG_NO_SANDBOX is set; build sandbox disabled");
            return false;
        }
        let ok = Command::new("unshare")
            .args(UNSHARE_ARGS)
            .arg("true")
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .status()
            .map(|s| s.success())
            .unwrap_or(false);
        if !ok {
            eprintln!(
                "warning: user namespaces unavailable on this host; \
                 running build steps WITHOUT sandbox isolation"
            );
        }
        ok
    })
}

/// Runs inside the new mount namespace: every host mount becomes read-only except
/// the build dir ($2), /tmp and /var/tmp, so a step can only write its own tree
/// (the target rootfs $1 is read-only too, even when it lives under /tmp)
/// (DESTDIR lives inside the build dir). /proc, /sys, /dev stay as they are.
const JAIL: &str = r#"
set -e
root=$1; rw=$2; step=$3
mount --make-rprivate /
# order matters: a later bind of /tmp would hide binds made under it. /tmp first, then the
# target rootfs (made read-only by the loop below), then the build dir on top (stays writable)
# A plain bind fails (EINVAL) when the directory holds a mount made by someone else, for instance the FUSE mount of
# an AppImage under /tmp: those submounts are locked in the new user namespace. --rbind carries them along instead.
for d in /tmp /var/tmp "$root" "$rw"; do [ -d "$d" ] && { mount --bind "$d" "$d" 2>/dev/null || mount --rbind "$d" "$d"; }; done
while read -r _ _ _ _ mp _; do
    case "$mp" in "$rw"|/tmp|/var/tmp|/proc*|/sys*|/dev*) continue;; esac
    mount -o remount,bind,ro "$mp" 2>/dev/null || true
done < /proc/self/mountinfo
cd "$PWD"  # re-resolve cwd in the new mount tree (inherited cwd still points at the old, now read-only mount)
exec sh -c "$step"
"#;

/// The command used to run a build step: wrapped in `unshare` when sandboxing
/// is available (read-only host, writable `rw` build dir, no network unless the
/// recipe sets `network = true`), a plain `sh -c` otherwise.
pub fn command(step: &str, root: &std::path::Path, rw: &std::path::Path, network: bool) -> Command {
    if available() {
        let mut cmd = Command::new("unshare");
        cmd.args(UNSHARE_ARGS);
        if !network {
            cmd.arg("--net");
        }
        cmd.args(["sh", "-c", JAIL, "sh"]).arg(root).arg(rw).arg(step);
        cmd
    } else {
        let mut cmd = Command::new("sh");
        cmd.arg("-c").arg(step);
        cmd
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(step: &str, root: &std::path::Path, rw: &std::path::Path) -> (bool, String) {
        let o = command(step, root, rw, false).output().unwrap();
        (o.status.success(), String::from_utf8_lossy(&o.stdout).into_owned())
    }

    #[test]
    fn jail_allows_only_the_build_dir_and_has_no_network() {
        if !available() {
            eprintln!("user namespaces unavailable: skipping");
            return;
        }
        let base = std::env::temp_dir().join(format!("lang-jail-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let (root, rw) = (base.join("root"), base.join("root/build"));
        std::fs::create_dir_all(&rw).unwrap();
        let home = std::env::var("HOME").unwrap();
        let probe = format!("{home}/.lang-jail-probe");
        assert!(run(&format!("touch '{}/ok'", rw.display()), &root, &rw).0, "build dir must be writable");
        assert!(!run(&format!("touch '{probe}'"), &root, &rw).0, "$HOME must be read-only");
        assert!(!std::path::Path::new(&probe).exists());
        assert!(!run(&format!("touch '{}/escape'", root.display()), &root, &rw).0, "the target root must be read-only");
        let (_, net) = run("cat /proc/net/dev", &root, &rw);
        let ifaces: Vec<&str> = net.lines().skip(2).map(|l| l.split(':').next().unwrap().trim()).collect();
        assert_eq!(ifaces, vec!["lo"], "only loopback in the empty network namespace");
        std::fs::remove_dir_all(&base).unwrap();
    }

    /// A mount made by someone else under /tmp (an AppImage's FUSE mount) used to break the jail: a plain bind of
    /// /tmp fails on locked submounts. The same situation is built here with a tmpfs mounted from an outer user
    /// namespace.
    #[test]
    fn jail_survives_a_foreign_submount_under_tmp() {
        if !available() {
            eprintln!("user namespaces unavailable: skipping");
            return;
        }
        let base = std::env::temp_dir().join(format!("lang-jail-sub-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let (root, rw, sub) = (base.join("root"), base.join("root/build"), base.join("sub"));
        std::fs::create_dir_all(&rw).unwrap();
        std::fs::create_dir_all(&sub).unwrap();
        let inner = command("echo jailed > ./probe && cat ./probe", &root, &rw, false);
        let mut outer = Command::new("unshare");
        outer.args(["--user", "--map-root-user", "--mount", "sh", "-c", "mount -t tmpfs tmpfs \"$1\" && shift && exec \"$@\"", "sh"]).arg(&sub);
        outer.arg(inner.get_program()).args(inner.get_args()).current_dir(&rw);
        let o = outer.output().unwrap();
        let _ = std::fs::remove_dir_all(&base);
        assert!(o.status.success(), "jail failed next to a foreign submount: {}", String::from_utf8_lossy(&o.stderr));
        assert!(String::from_utf8_lossy(&o.stdout).contains("jailed"));
    }
}
