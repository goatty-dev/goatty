# A host to test against: sshd with the login methods the app supports.
# goattyd isn't in the image: `run.sh goattyd FILE` adds it for dev, and the
# app's own way of installing it is tested with fresh.
FROM debian:trixie-slim
RUN apt-get update && apt-get install -y --no-install-recommends \
      openssh-server zsh vim-tiny less procps iproute2 ca-certificates curl locales \
      libpam-google-authenticator \
 && sed -i 's/# en_US.UTF-8/en_US.UTF-8/' /etc/locale.gen && locale-gen && update-locale LANG=en_US.UTF-8 \
 && mkdir -p /run/sshd && rm -f /etc/ssh/ssh_host_* \
 && sed -i '/@include common-auth/a auth required pam_google_authenticator.so nullok' /etc/pam.d/sshd
COPY entrypoint.sh /usr/local/bin/
COPY sshd_config /etc/ssh/sshd_config
RUN chmod +x /usr/local/bin/entrypoint.sh \
 && for u in dev second twofactor keyonly fresh; do useradd -m -s /bin/bash $u; echo "$u:goatty-test" | chpasswd; done
EXPOSE 22 2222
ENTRYPOINT ["/usr/local/bin/entrypoint.sh"]
