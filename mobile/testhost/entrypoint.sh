#!/bin/sh
set -e
ssh-keygen -q -A
# One-time codes for `twofactor`: scratch codes 10000001 to 10000060, each
# valid once (`run.sh codes` or a new container has them all again).
f=/home/twofactor/.google_authenticator
{ echo JBSWY3DPEHPK3PXP; echo '" TOTP_AUTH'; seq 10000001 10000060; } > $f
chown twofactor $f && chmod 400 $f
/usr/sbin/sshd -f /etc/ssh/sshd_config -E /var/log/sshd.log
exec sleep infinity
