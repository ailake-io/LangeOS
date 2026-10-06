# Start the Wayland session when a regular user logs in on tty1 (never as root).
if [ -z "$WAYLAND_DISPLAY" ] && [ "$(tty)" = /dev/tty1 ] && [ "$(id -u)" != 0 ] && command -v labwc >/dev/null; then
    XDG_RUNTIME_DIR=/tmp/xdg-$(id -u)
    mkdir -p -m 0700 "$XDG_RUNTIME_DIR"
    if [ -O "$XDG_RUNTIME_DIR" ]; then   # refuse a directory pre-created by someone else
        export XDG_RUNTIME_DIR XDG_SESSION_TYPE=wayland LIBSEAT_BACKEND=seatd
        # programs from Flatpak and ~/.local show up in the launcher and the Applications menu
        export XDG_DATA_DIRS="${XDG_DATA_HOME:-$HOME/.local/share}:${XDG_DATA_HOME:-$HOME/.local/share}/flatpak/exports/share:/var/lib/flatpak/exports/share:/usr/local/share:/usr/share"
        # software (pixman) rendering inside a hypervisor, the GPU renderer (Mesa) on real hardware
        if [ -z "$WLR_RENDERER" ] && grep -q hypervisor /proc/cpuinfo; then
            export WLR_RENDERER=pixman
            # VirtualBox VMSVGA (vmwgfx) rejects atomic commits and the hardware cursor: black screen without these
            export WLR_DRM_NO_ATOMIC=1 WLR_NO_HARDWARE_CURSORS=1
        fi
        # a D-Bus session bus for everything in the session (Flatpak and Steam need one; portals use it too)
        if [ -z "$DBUS_SESSION_BUS_ADDRESS" ] && command -v dbus-run-session >/dev/null 2>&1; then exec dbus-run-session -- labwc; fi
        exec labwc
    fi
fi
