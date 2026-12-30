#!/bin/sh
set -e
ssh-keygen -q -A
# One-time codes for `twofactor`: scratch codes 10000001 to 10000060, each
# valid once (`run.sh codes` or a new container has them all again).
f=/home/twofactor/.google_authenticator
{ echo JBSWY3DPEHPK3PXP; echo '" TOTP_AUTH'; seq 10000001 10000060; } > $f
chown twofactor $f && chmod 400 $f
touch /etc/ssh/ca.pub
echo "$TAILNET" > /var/lib/tailscale-test/address
/usr/sbin/sshd -f /etc/ssh/sshd_config -E /var/log/sshd.log
# Another computer, as far as SSH can tell: its own key, on port 2300 inside.
ssh-keygen -q -t ed25519 -N '' -f /etc/ssh/other_key
/usr/sbin/sshd -f /dev/null -h /etc/ssh/other_key -p 2300 -E /var/log/sshd-other.log
# A hardened one, on port 2301 inside: one slow key exchange, and new keys
# after every megabyte.
/usr/sbin/sshd -f /dev/null -h /etc/ssh/other_key -p 2301 -E /var/log/sshd-hardened.log \
  -o KexAlgorithms=diffie-hellman-group16-sha512 -o RekeyLimit=1M
exec sleep infinity
