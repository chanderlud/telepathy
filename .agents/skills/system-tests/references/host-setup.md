# Host setup

Both runners need Docker with Compose v2, Python 3.12, a Rust toolchain, `iproute2`, `iptables`, `iputils-ping`, `util-linux` and `tc`. The local runner also needs `slirp4netns` and unprivileged user namespaces, on Linux or WSL. The privileged runner needs non-interactive `sudo`.

Docker socket access is equivalent to root on the host, whichever runner you use. Neither runner is a sandbox for untrusted code.

## When the only account is root

Both runners refuse to start as root, which is the default account of a new WSL distribution and of many containers. When the user asks for environment setup, make a normal user, and give that user the checkout, the Rust toolchain and the venv:

```sh
useradd --create-home --shell /bin/bash --groups docker telepathy
echo 'telepathy ALL=(ALL) NOPASSWD:ALL' >/etc/sudoers.d/telepathy
chmod 0440 /etc/sudoers.d/telepathy
su - telepathy
```

The `docker` group gives the user the Docker socket. The sudoers file gives the privileged runner its non-interactive `sudo`, and the local runner does not need it.

## Enable unprivileged user namespaces

These settings weaken host policy, so change them only when the user asks for environment setup. Otherwise use the privileged runner.

On Ubuntu or WSL:

```sh
sudo apt-get update && sudo apt-get install slirp4netns
sudo tee /etc/sysctl.d/99-telepathy-userns.conf >/dev/null <<'EOF'
kernel.unprivileged_userns_clone=1
user.max_user_namespaces=15000
EOF
sudo sysctl --system
```

Ubuntu may also restrict user namespaces through AppArmor. Prefer an AppArmor allowlist for this runner. If the user accepts a host-wide setting instead:

```sh
sudo tee /etc/sysctl.d/99-telepathy-userns-apparmor.conf >/dev/null <<'EOF'
kernel.apparmor_restrict_unprivileged_userns=0
EOF
sudo sysctl --system
```

Then run `system-tests/run-in-user-namespace.sh` without arguments. It prints `namespace preflight passed` when the host supports it.
