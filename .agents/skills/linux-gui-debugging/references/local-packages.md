# Local packages without root

`run-linux-debug.sh` looks for a keyring daemon in `/tmp/xvfb-local/root` when none is on `PATH`. If `ls /tmp/xvfb-local/root/usr/bin/` shows the tools, only the two exports are needed.

```sh
mkdir -p /tmp/xvfb-local && cd /tmp/xvfb-local
apt-get download xvfb xserver-common libxfont2 libxkbfile1 x11-xkb-utils \
  libfontenc1 xdotool libxdo3 xclip scrot gnome-keyring \
  libgcr-base-3-1 libgcr-ui-3-1 libgck-1-0 libsecret-1-0
for package in *.deb; do dpkg -x "$package" root; done
export LD_LIBRARY_PATH=/tmp/xvfb-local/root/usr/lib/x86_64-linux-gnu
export PATH=/tmp/xvfb-local/root/usr/bin:$PATH
```
