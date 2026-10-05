# Start the Wayland session when a regular user logs in on tty1 (never as root).
if [ -z "$WAYLAND_DISPLAY" ] && [ "$(tty)" = /dev/tty1 ] && [ "$(id -u)" != 0 ] && command -v labwc >/dev/null; then
    XDG_RUNTIME_DIR=/tmp/xdg-$(id -u)
    mkdir -p -m 0700 "$XDG_RUNTIME_DIR"
    if [ -O "$XDG_RUNTIME_DIR" ]; then   # refuse a directory pre-created by someone else
        export XDG_RUNTIME_DIR XDG_SESSION_TYPE=wayland LIBSEAT_BACKEND=seatd
        # software (pixman) rendering inside a hypervisor, the GPU renderer (Mesa) on real hardware
        if [ -z "$WLR_RENDERER" ] && grep -q hypervisor /proc/cpuinfo; then export WLR_RENDERER=pixman; fi
        exec labwc
    fi
fi
