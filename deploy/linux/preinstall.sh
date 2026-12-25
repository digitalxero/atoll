#!/bin/sh
set -eu

if ! getent group atoll >/dev/null; then
    groupadd --system atoll
fi
if [ "$(id -u atoll 2>/dev/null || true)" = "0" ]; then
    echo "The atoll account must not be root" >&2
    exit 1
fi
if ! getent passwd atoll >/dev/null; then
    useradd --system --gid atoll --home-dir /var/lib/atoll \
        --no-create-home --shell /usr/sbin/nologin --comment 'Atoll' atoll
fi
