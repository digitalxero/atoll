#!/bin/bash
# Run only inside a fresh Debian 12 or Rocky 9 job container.
set -euo pipefail
[[ "${ATOLL_DISPOSABLE:-}" = 1 && $(id -u) = 0 && ! -e /var/lib/atoll ]]
format=${1:?deb or rpm}
base=$(realpath "${2:?candidate directory}")
repo=${3:-}
checksum=$(sha256sum "$base/candidate/atoll" | cut -d ' ' -f 1)
version=$("$base/candidate/atoll" --version)
release=${version#atoll }
native=${release/-preview./-0.preview.}
[[ $native == *-0.preview.* ]]
if [[ -z $repo ]]; then
    case $format in
        deb) dpkg -i "$base/packages/atoll_${native}_amd64.deb";;
        rpm) rpm -i "$base/packages/atoll-${native}.x86_64.rpm";;
        *) exit 2;;
    esac
else
    case $repo in
        https://gitlab.com/api/v4/projects/*/packages/generic/atoll-linux-preview/1)
            key=deploy/keys/atoll.asc
            [[ $(sha256sum "$key" | cut -d ' ' -f 1) == 763d743c6a007710b875cb81831ab6f5fd4e42c03b5a977ef8db9f255b8c644c ]]
            ;;
        file:///*) key=${repo#file://}/atoll.asc;;
        *) exit 2;;
    esac
    case $format in
        deb)
            install -m 0644 "$key" /usr/share/keyrings/atoll.asc
            list=/etc/apt/sources.list.d/atoll.list
            echo "deb [arch=amd64 signed-by=/usr/share/keyrings/atoll.asc] $repo/apt preview main" > "$list"
            options=(-o Dir::Etc::sourcelist="$list" -o Dir::Etc::sourceparts=- -o APT::Update::Error-Mode=any)
            apt-get "${options[@]}" update
            apt-get "${options[@]}" -y install "atoll=$native"
            ;;
        rpm)
            install -m 0644 "$key" /etc/pki/rpm-gpg/ATOLL
            cat > /etc/yum.repos.d/atoll.repo <<REPO
[atoll-preview]
name=Atoll preview
baseurl=$repo/rpm
enabled=1
gpgcheck=1
repo_gpgcheck=1
gpgkey=file:///etc/pki/rpm-gpg/ATOLL
REPO
            dnf -y --disablerepo='*' --enablerepo=atoll-preview --setopt=install_weak_deps=False install "atoll-$native"
            ;;
        *) exit 2;;
    esac
fi

echo "$checksum  /usr/bin/atoll" | sha256sum --check -
[[ $(atoll --version) = "$version" ]]
[[ $(stat -c '%a:%U:%G' /var/lib/atoll) == '700:atoll:atoll' ]]
[[ $(getent passwd atoll) == *:/usr/sbin/nologin ]]
unit=/usr/lib/systemd/system/atoll.service
grep -qx 'User=atoll' "$unit"
grep -qx 'ExecStart=/usr/bin/atoll run --dir /var/lib/atoll' "$unit"
runuser -u atoll -- sh -eu <<'CHECK'
umask 077
cd /var/lib/atoll
export ATOLL_HOME=/var/lib/atoll/node-1
start() {
    /usr/bin/atoll run --dir /var/lib/atoll &
    pid=$!
    i=0
    until atoll status 2>/dev/null | grep -q '"ready": true'; do
        kill -0 "$pid"
        i=$((i+1))
        test "$i" -lt 150
        sleep 0.2
    done
    test "$(stat -c %a node-1/client.toml)" = 600
}
stop() {
    kill -TERM "$pid"
    wait "$pid"
}
start
atoll write orders '{"customer_id":"install","id":"1","status":"saved"}'
stop
start
atoll sql 'select status from orders' | grep -q saved
atoll backup >/dev/null
stop
CHECK
case $format in
    deb) dpkg --purge atoll;;
    rpm) rpm -e atoll;;
esac
test ! -e /usr/bin/atoll
test -s /var/lib/atoll/node-1/group-1.redb
test -s /var/lib/atoll/node-1/client.toml
getent passwd atoll >/dev/null
echo "PASS $format install, account, write, restart, read, backup, removal and data preservation"
