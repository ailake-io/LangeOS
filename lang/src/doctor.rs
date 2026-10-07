//! `lang doctor`: checks the host for what the recipes and `lang image build` still need from it
//! (documented deviations: these are not built by lang yet) and says how to get each missing piece.

use std::process::{Command, Stdio};

/// (what, why, apt package hint)
const TOOLS: &[(&str, &str, &str)] = &[
    (
        "gcc",
        "host compiler used by every recipe (with the musl wrapper)",
        "build-essential",
    ),
    ("make", "build driver", "build-essential"),
    ("bison", "grub, doas (parser generators)", "bison"),
    ("flex", "grub", "flex"),
    ("python3", "grub, image tooling", "python3"),
    ("meson", "openrc", "meson"),
    ("ninja", "openrc", "ninja-build"),
    ("pkg-config", "openrc", "pkg-config"),
    ("bc", "linux kernel", "bc"),
    ("tar", "images", "tar"),
    ("sfdisk", "disk images (MBR/GPT)", "fdisk"),
    ("mke2fs", "ext4 images", "e2fsprogs"),
    ("mkfs.vfat", "FAT boot/ESP images", "dosfstools"),
    ("mcopy", "FAT images and the UEFI ISO", "mtools"),
    ("xorriso", "ISO images", "xorriso"),
    (
        "fakeroot",
        "root-owned ext4 images without root",
        "fakeroot",
    ),
    ("cpio", "ISO initramfs", "cpio"),
    ("qemu-img", "qcow2 images", "qemu-utils"),
    ("unshare", "build sandbox", "util-linux"),
];

/// Optional: only for some targets.
const OPTIONAL: &[(&str, &str, &str)] = &[
    (
        "qemu-aarch64",
        "aarch64 images (applet links for the foreign busybox)",
        "qemu-user",
    ),
    (
        "aarch64-linux-gnu-gcc",
        "cross-compiling lang for aarch64",
        "gcc-aarch64-linux-gnu",
    ),
    (
        "rsign",
        "signing the repository INDEX (or minisign)",
        "cargo install rsign2",
    ),
];

fn have(tool: &str) -> bool {
    Command::new("sh")
        .args(["-c", &format!("command -v {tool}")])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .map(|s| s.success())
        .unwrap_or(false)
}

fn userns_ok() -> bool {
    Command::new("unshare")
        .args([
            "--user",
            "--map-root-user",
            "--mount",
            "--pid",
            "--fork",
            "--net",
            "true",
        ])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .map(|s| s.success())
        .unwrap_or(false)
}

/// Returns the number of missing required items.
pub fn run() -> usize {
    let mut missing = 0;
    let mut line = |ok: bool, name: &str, why: &str, fix: &str, required: bool| {
        if ok {
            println!("  ok       {name:<22} {why}");
        } else {
            if required {
                missing += 1;
            }
            println!(
                "  {}  {name:<22} {why}\n             fix: {fix}",
                if required { "MISSING " } else { "optional" }
            );
        }
    };
    println!("Host tools:");
    for (t, why, apt) in TOOLS {
        line(have(t), t, why, &format!("sudo apt install {apt}"), true);
    }
    line(
        std::path::Path::new("/usr/include/gelf.h").exists(),
        "libelf headers",
        "linux kernel objtool",
        "sudo apt install libelf-dev",
        true,
    );
    println!("Sandbox:");
    let ok = userns_ok();
    let restrict =
        std::fs::read_to_string("/proc/sys/kernel/apparmor_restrict_unprivileged_userns")
            .unwrap_or_default();
    line(
        ok,
        "user namespaces",
        "isolated, offline builds (without them builds fail closed; trusted local development can explicitly set LANG_ALLOW_UNSANDBOXED=1)",
        if restrict.trim() == "1" {
            "AppArmor blocks them: sudo sysctl kernel.apparmor_restrict_unprivileged_userns=0 (or contrib/apparmor/lang-unshare: same exposure, scoped to unshare; dev/build machines only)"
        } else {
            "enable unprivileged user namespaces in the kernel (sysctl kernel.unprivileged_userns_clone=1 / user.max_user_namespaces)"
        },
        true,
    );
    println!("Optional (other targets):");
    for (t, why, apt) in OPTIONAL {
        line(have(t), t, why, &format!("sudo apt install {apt}"), false);
    }
    println!();
    if missing == 0 {
        println!("host ready");
    } else {
        println!("{missing} required item(s) missing");
    }
    missing
}
