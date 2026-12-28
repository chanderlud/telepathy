# Host setup

The runner needs Linux or WSL with Docker and Compose v2, Python 3.12, a Rust toolchain, `iproute2`, `iptables`, `iputils-ping`, `util-linux`, `tc`, `slirp4netns` and unprivileged user namespaces.

Docker socket access is equivalent to root on the host. The runner is not a sandbox for untrusted code.

## Enable unprivileged user namespaces

This command succeeds when they work:

```sh
unshare --user --map-root-user --net --mount true
```

If it fails on a Coder workspace, the workspace predates the image that allows it. Install the missing parts there without asking:

```sh
sudo apt-get update && sudo apt-get install -y slirp4netns
sudo tee /etc/apparmor.d/unshare >/dev/null <<'EOF'
abi <abi/4.0>,
include <tunables/global>

profile unshare /usr/bin/unshare flags=(unconfined) {
  userns,

  include if exists <local/unshare>
}
EOF
sudo apparmor_parser --replace /etc/apparmor.d/unshare
```

On any other machine these settings weaken host policy, so change them only when the user asks for environment setup. The same AppArmor profile works on Ubuntu 24.04. The kernel may also need these settings:

```sh
sudo tee /etc/sysctl.d/99-telepathy-userns.conf >/dev/null <<'EOF'
kernel.unprivileged_userns_clone=1
user.max_user_namespaces=15000
EOF
sudo sysctl --system
```

Then run `system-tests/run-in-user-namespace.sh` without arguments. It prints `namespace preflight passed` when the host supports it.
