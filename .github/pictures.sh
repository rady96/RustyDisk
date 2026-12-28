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

# session <display> <theme> <appearance>: opens the app on a screen of its own, moves around with the keyboard and takes pictures.
session() {
  export DISPLAY=:$1
  Xvfb ":$1" -screen 0 1080x680x24 +extension GLX > /dev/null 2>&1 &
  sleep 2
  sudo env DISPLAY="$DISPLAY" LIBGL_ALWAYS_SOFTWARE=1 HOME=/root RUSTYDISK_SETTINGS="theme=$2
appearance=$3" "$app" > "pictures/log-$2-$3.txt" 2>&1 &
  sleep 12
  xdotool search --name RustyDisk windowmove 0 0 windowsize 1080 680 windowfocus mousemove 1079 679
  shot() { sleep 2; import -window root "pictures/$name-$1.png"; }
  local name=$2-$3
  shot disks
  xdotool key --delay 150 Tab Tab Tab Tab Return; shot cleanup
  xdotool key --delay 150 Tab Return; shot boot
  xdotool key --delay 150 Tab Return; shot settings
}
click() { xdotool mousemove "$1" "$2" click 1; }
n=20
for look in "Apple Light" "Apple Dark" "Windows Light" "Simple Light" "Hacker Dark" "RustyDisk Dark"; do
  ( session $((n)) $look ) &
  n=$((n + 1))
  [ $((n % 3)) = 2 ] && { sleep 40; sudo pkill -x rustydisk; }
done
sleep 1

session 40 RustyDisk Light
name=RustyDisk-Light
xdotool key --delay 150 shift+Tab shift+Tab shift+Tab shift+Tab shift+Tab Return
click 560 112; shot picked
xdotool mousemove 560 112 click 3; shot menu; xdotool key Escape
# Add a partition the way a person would, then check that it is really there.
row=$((125 + 98 * (2 + $(lsblk -dno NAME,TYPE | grep -v ^zram | grep -c disk)))) # the buttons are below the last disk; the app leaves out memory
click 966 112; click 260 $row; shot flow-1-new
xdotool key Return; shot flow-2-added
click 1000 575; shot flow-3-confirm
xdotool key shift+Tab; xdotool key Return; sleep 6; shot flow-4-done
sudo udevadm settle
lsblk -no NAME,FSTYPE "$disk" | tee pictures/flow.txt
[ "$(lsblk -no FSTYPE "${disk}p3")" = ext4 ]
# A speed test draws a graph.
click 90 80; shot health; click 300 120; sleep 1; xdotool key Return; shot testing; xdotool mousemove 1079 679; sleep 8; shot speed
# Choose another theme and start again: it has to be remembered.
sudo pkill -x rustydisk; sleep 1
sudo env DISPLAY=:40 LIBGL_ALWAYS_SOFTWARE=1 "$app" > pictures/log-kept.txt 2>&1 & sleep 8
xdotool search --name RustyDisk windowmove 0 0 windowsize 1080 680 windowfocus
xdotool key --delay 150 Tab Tab Tab Tab Tab Tab Return; sleep 1
xdotool key --delay 150 Tab Tab Tab Tab Tab Tab Tab Return; shot kept-1
sudo pkill -x rustydisk; sleep 1
sudo env DISPLAY=:40 LIBGL_ALWAYS_SOFTWARE=1 "$app" >> pictures/log-kept.txt 2>&1 & sleep 8
xdotool search --name RustyDisk windowmove 0 0 windowsize 1080 680 windowfocus
shot kept-2
click 226 643; sleep 2; click 120 125; sleep 3; xdotool key Return; sleep 9; xdotool mousemove 1079 679; shot hacker-speed
sudo cat "$HOME/.config/rustydisk/settings" | tee pictures/kept.txt
grep -q "theme=Hacker" pictures/kept.txt
sudo pgrep -x rustydisk
sudo pkill -x rustydisk
