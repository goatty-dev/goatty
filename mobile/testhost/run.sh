#!/bin/sh
# Start the test host (a container), or change its network.
#
#   run.sh up          build and start; SSH on 127.0.0.1:2200 (password, keys)
#                      and :2201 (keyboard-interactive only)
#   run.sh down        stop and remove it
#   run.sh slow        120 ms round trip with jitter and 1 % loss (cellular)
#   run.sh narrow      1 Mbit/s, for floods of output
#   run.sh outage      drop every packet the host sends
#   run.sh ok          normal network again
#   run.sh rotate-keys new SSH host keys, as after a reinstall
#   run.sh goattyd FILE    install this goattyd for users dev and second
#   run.sh key LINE    let users dev and keyonly log in with this public key
#   run.sh ca LINE     let everyone in whose key this authority signed
#   run.sh codes       make all one-time codes of `twofactor` valid again
#
# TESTHOST_NAME and TESTHOST_PORT (then also the next port) make a second one,
# for tests next to a phone that uses the first.
# TESTHOST_TAILNET, an address of this computer in its tailnet, publishes the
# port 7432 there: goattyd over Tailscale, for dev (goattyd net enable --port
# 7432). Only paired devices get in.
#
# User `dev`, password `goatty-test`, and `second` for tests with two hosts.
# Others: `fresh` (no goattyd), `keyonly`,
# `twofactor` (password, then a code from 10000001 to 10000060).
set -eu
name=${TESTHOST_NAME:-goatty-mobile-testhost}
port=${TESTHOST_PORT:-2200}
# A file named from where this was called.
file=${2:-}
case "$file" in /* | "") ;; *) file=$PWD/$file ;; esac
cd "$(dirname "$0")"
in_host() { docker exec "$name" "$@"; }
case "${1:-}" in
  up)
    docker build -q -t goatty-mobile-testhost . >/dev/null
    docker rm -f "$name" >/dev/null 2>&1 || true
    tailnet=${TESTHOST_TAILNET:-}
    docker run -d --init --name "$name" --hostname testhost --cap-add NET_ADMIN --memory 512m \
      -p "127.0.0.1:$port:22" -p "127.0.0.1:$((port + 1)):2222" \
      ${tailnet:+-p "$tailnet:7432:7432"} -e "TAILNET=${tailnet:-100.64.0.1}" goatty-mobile-testhost >/dev/null
    for _ in $(seq 50); do in_host pgrep -x sshd >/dev/null 2>&1 && exit 0; sleep 0.1; done
    echo "sshd didn't start" >&2; exit 1 ;;
  down) docker rm -f "$name" >/dev/null ;;
  slow) in_host tc qdisc replace dev eth0 root netem delay 120ms 25ms loss 1% ;;
  train-3g) in_host tc qdisc replace dev eth0 root netem delay 350ms 100ms loss 5% rate 250kbit ;;
  narrow) in_host tc qdisc replace dev eth0 root tbf rate 1mbit burst 16kb latency 400ms ;;
  outage) in_host tc qdisc replace dev eth0 root netem loss 100% ;;
  ok) in_host tc qdisc del dev eth0 root 2>/dev/null || true ;;
  goattyd)
    for u in dev second; do
      docker exec -i "$name" sh -c "umask 022; d=/home/$u/.local; mkdir -p \$d/bin; cat > \$d/bin/goattyd; chmod 755 \$d/bin/goattyd; chown -R $u:$u \$d" <"$file"
    done ;;
  rotate-keys) in_host sh -c 'rm -f /etc/ssh/ssh_host_*; ssh-keygen -q -A; pkill -HUP -o -x sshd' ;;
  codes) in_host sh -c 'f=/home/twofactor/.google_authenticator; { echo JBSWY3DPEHPK3PXP; echo "\" TOTP_AUTH"; seq 10000001 10000060; } > $f; chown twofactor $f; chmod 400 $f' ;;
  key)
    for u in dev keyonly; do
      docker exec -i "$name" sh -c "install -d -m 700 -o $u -g $u /home/$u/.ssh; cat >> /home/$u/.ssh/authorized_keys; chown $u /home/$u/.ssh/authorized_keys; chmod 600 /home/$u/.ssh/authorized_keys" <<KEY
$2
KEY
    done ;;
  ca) docker exec -i "$name" sh -c 'cat > /etc/ssh/ca.pub' <<KEY
$2
KEY
    ;;
  *) sed -n '2,28p' "$0"; exit 2 ;;
esac
