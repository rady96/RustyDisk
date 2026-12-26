#!/usr/bin/env bash
# Opens the app on a disk image and takes pictures of each page. Only for GitHub's own machines.
set -euo pipefail
[ -n "${CI:-}" ] || { echo "This is only for GitHub's machines."; exit 1; }
mkdir -p pictures
app=target/debug/rustydisk
work=$(mktemp -d) # outside the project, so nothing trips over the mounted folder
a=$work/a.img b=$work/b.img
truncate -s 900M "$a"
truncate -s 600M "$b"

if [ "$(uname)" = Darwin ]; then
  disk=$(hdiutil attach -nomount -imagekey diskimage-class=CRawDiskImage "$a" | awk '{print $1}')
  hdiutil attach -nomount -imagekey diskimage-class=CRawDiskImage "$b"
  diskutil partitionDisk "$disk" GPT APFS Photos 400M ExFAT SHARE 200M "Free Space" "" R
  sudo "$app" > pictures/log.txt 2>&1 &
  sleep 20
  screencapture -x pictures/disks.png
  sudo pgrep -x rustydisk
  sudo pkill -x rustydisk
  exit
fi

disk=$(sudo losetup -fP --show "$a")
sudo losetup -fP "$b"
printf 'label: gpt\n,400M,L,\n,200M,L,\n' | sudo sfdisk -q "$disk"
sudo udevadm settle
sudo mkfs.ext4 -q -L Photos "${disk}p1"
sudo mkfs.exfat -L SHARE "${disk}p2" > /dev/null
mkdir "$work/mnt" && sudo mount "${disk}p1" "$work/mnt"
export DISPLAY=:9
Xvfb :9 -screen 0 1080x680x24 +extension GLX > /dev/null 2>&1 &
sleep 2
shot() { sleep 1.5; import -window root "pictures/$1.png"; }
click() { xdotool mousemove "$1" "$2" click 1; }
for look in light dark; do
  dark=(); [ $look = dark ] && dark=(RUSTYDISK_DARK=1)
  sudo env DISPLAY=:9 LIBGL_ALWAYS_SOFTWARE=1 "${dark[@]}" "$app" > "pictures/log-$look.txt" 2>&1 &
  sleep 8
  xdotool search --name RustyDisk windowmove 0 0 windowsize 1080 680 windowfocus
  shot "$look-disks"
  click 90 80;  shot "$look-health"
  click 90 124; shot "$look-recover"
  click 90 168; shot "$look-cleanup"
  click 330 170; shot "$look-dialog"
  xdotool key Escape
  click 90 36; click 560 130; shot "$look-picked"
  xdotool mousemove 560 130 click 3; shot "$look-menu"; xdotool key Escape
  if [ $look = light ]; then
    # Add a partition the way a person would, then check that it is really there.
    row=$((116 + 98 * (2 + $(lsblk -dno TYPE | grep -c disk)))) # the buttons are below the last disk
    click 966 107; click 250 $row; shot flow-1-new
    xdotool key Return; shot flow-2-added
    click 1010 575; shot flow-3-confirm
    xdotool key shift+Tab; xdotool key Return; sleep 6; shot flow-4-done
    sudo udevadm settle
    lsblk -no NAME,FSTYPE "$disk" | tee pictures/flow.txt
    [ "$(lsblk -no FSTYPE "${disk}p3")" = ext4 ]
  fi
  sudo pgrep -x rustydisk
  sudo pkill -x rustydisk
  sleep 1
done
