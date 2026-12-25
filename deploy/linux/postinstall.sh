#!/bin/sh
set -eu
# Leave existing volumes and data under operator control.
if [ ! -d /var/lib/atoll ]; then
    install -d -m 0700 -o atoll -g atoll /var/lib/atoll
fi
if [ -d /run/systemd/system ] && command -v systemctl >/dev/null; then
    systemctl daemon-reload
fi
