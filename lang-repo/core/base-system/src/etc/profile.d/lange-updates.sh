# Say loudly when security updates are pending (the index is refreshed by the daily cron job).
if [ -r /var/lib/lang/pending ]; then
    n=$(sed -n 's/^security //p' /var/lib/lang/pending)
    if [ "${n:-0}" -gt 0 ] 2>/dev/null && [ -t 1 ]; then
        printf '\033[1;31m!! %s SECURITY update(s) pending: %s\033[0m\n   Install them with: doas lange-update --security\n' "$n" "$(sed -n 's/^security-packages //p' /var/lib/lang/pending)"
    fi
fi
unset n
