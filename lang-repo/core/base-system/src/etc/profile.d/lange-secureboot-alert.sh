# Shown at login while the firmware no longer enforces Secure Boot (written by lange-secureboot check at boot).
if [ -r /run/lange-secureboot-alert ]; then
    printf '\n\033[1;31m!! %s\033[0m\n\n' "$(cat /run/lange-secureboot-alert)"
fi
