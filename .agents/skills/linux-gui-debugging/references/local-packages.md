# Local packages without root

`run-linux-debug.sh` takes the keyring daemon from `PATH`, so run it in a shell with the two exports below. If `ls ~/.cache/xvfb-local/root/usr/bin/` shows the tools, only those are needed.

```sh
mkdir -p ~/.cache/xvfb-local && cd ~/.cache/xvfb-local
apt-get download xvfb xserver-common libxfont2 libxkbfile1 x11-xkb-utils \
  libfontenc1 xdotool libxdo3 xclip scrot gnome-keyring \
  libgcr-base-3-1 libgcr-ui-3-1 libgck-1-0 libsecret-1-0
for package in *.deb; do dpkg -x "$package" root; done
export LD_LIBRARY_PATH=~/.cache/xvfb-local/root/usr/lib/x86_64-linux-gnu
export PATH=~/.cache/xvfb-local/root/usr/bin:$PATH
```
