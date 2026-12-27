"""Makes bootable USB drives as images, then starts them in virtual machines. Only for GitHub's own machines."""
import os, subprocess, sys, time
sys.path.insert(0, os.path.dirname(__file__))
from vm import VM

assert os.environ.get("CI"), "This is only for GitHub's machines."

def sh(cmd, ok=True):
    print("$", cmd, flush=True)
    r = subprocess.run(cmd, shell=True, capture_output=True, text=True)
    print((r.stdout + r.stderr)[-20000:], flush=True)
    if ok and r.returncode: raise SystemExit(f"failed: {cmd}")
    return r.stdout.strip()

def make(img, gb, iso, *answers):
    """Uses RustyDisk itself on a disk image, checks the file systems and returns the image."""
    img = f"/mnt/{img}.img"
    sh(f"sudo rm -f {img}; sudo truncate -s {gb}G {img}; sudo chmod 666 {img}")
    dev = sh(f"sudo losetup -fP --show {img}")
    quoted = " ".join(f"'{a}'" for a in answers)
    sh(f"sudo target/release/examples/usb {dev[5:]} {iso} {quoted}")
    sh(f"sudo sfdisk -l {dev}; lsblk -o NAME,SIZE,FSTYPE,LABEL {dev}")
    for part in sh(f"lsblk -lnpo NAME {dev}").split()[1:]:
        fs = sh(f"sudo blkid -o value -s TYPE {part}")
        if "exact" not in quoted.lower() and fs in ("vfat", "ext4"):
            sh(f"sudo {'fsck.fat -n' if fs == 'vfat' else 'e2fsck -fn'} {part}")
    sh(f"sudo losetup -d {dev}")
    return img

def mounted(img, part, cmd):
    dev = sh(f"sudo losetup -rfP --show {img}")
    try: return sh(f"sudo mkdir -p /tmp/look && sudo mount -o ro,noload {dev}p{part} /tmp/look 2>/dev/null || sudo mount -o ro {dev}p{part} /tmp/look; cd /tmp/look && ({cmd}); cd / && sudo umount /tmp/look")
    finally: sh(f"sudo losetup -d {dev}")

def same(img, iso):
    """Every file from the ISO has to be on the drive, unchanged. The start menus are changed on purpose."""
    dev = sh(f"sudo losetup -rfP --show {img}")
    try: sh(f"sudo mkdir -p /tmp/usb /tmp/iso && sudo mount -o ro {dev}p1 /tmp/usb && sudo mount -o ro,loop {iso} /tmp/iso; find /tmp/usb/[eE][fF][iI] -type f | xargs ls -l; "
            "cd /tmp/iso && sudo find . -type f ! -name '*.cfg' ! -name '*.conf' ! -path './EFI/BOOT/fb*.efi' -print0 | sudo xargs -0 -P4 -n20 sh -c 'for f; do cmp \"$f\" \"/tmp/usb/$f\" || echo \"differs: $f\"; done' sh | tee /tmp/differs | head -20; cd /; sudo umount /tmp/iso /tmp/usb; ! grep -q . /tmp/differs")
    finally: sh(f"sudo losetup -d {dev}")

def both(img, name, seconds, *words, menu=None):
    """Old PCs and new PCs both have to start it."""
    for uefi in (False, True):
        v = VM([img], uefi=uefi, name=f"{name}-{'uefi' if uefi else 'bios'}", snapshot=True)
        if menu: v.see(120, menu, *words); v.key("ret")
        v.see(seconds, *words); v.stop()

def debian():
    iso = "/mnt/debian.iso"
    both(make("exact", 4, iso), "debian-exact", 180, "user@debian", "debian login", menu="Live system")
    img = make("keep", 5, iso, "0=Linux that", "2=1")
    v = VM([img], name="debian-keep")
    v.see(120, "Live system"); v.key("ret")
    v.see(240, "user@debian")
    v.type("echo kept > proof; sync; sudo poweroff\n")
    assert gone(v, 90), "it did not turn off"
    print(mounted(img, 2, "sudo find . -maxdepth 4 | head -30"))
    v = VM([img], name="debian-again")
    v.see(120, "Live system"); v.key("ret")
    v.see(240, "user@debian")
    v.type("cat proof\n"); v.see(20, "kept"); v.stop()
    prove()

def gone(v, seconds):
    end = time.time() + seconds
    while time.time() < end:
        if v.p.poll() is not None: return True
        time.sleep(1)
    v.shot("still-on"); v.stop()
    return False

def ubuntu():
    iso = "/mnt/ubuntu.iso"
    img = make("keep", 12, iso, "0=Linux that", "2=3")
    v = VM([img], name="ubuntu-keep")
    v.see(120, "Try or Install"); v.key("ret")
    v.see(400, "Choose your language", "Welcome to Ubuntu", "Type to search")
    time.sleep(20); v.stop()
    look = mounted(img, 2, "sudo find . -maxdepth 3 | head -40; test -d upper/etc")
    assert "upper/etc" in look, "nothing was kept"
    both(make("exact", 8, iso), "ubuntu-exact", 400, "Choose your language", "Welcome to Ubuntu", "Type to search", menu="Try or Install")

def files():
    for name, gb, seen in (("arch", 4, ["root@archiso"]), ("fedora", 5, ["Install Fedora", "Welcome to Fedora", "Not Now", "Live System User"])):
        img = make(name, gb, f"/mnt/{name}.iso", "0=Copied files")
        same(img, f"/mnt/{name}.iso")
        for n in range(3 if name == "fedora" else 1):
            v = VM([img], name=f"{name}-files-{n}", snapshot=True)
            v.see(300, *seen); v.stop()

def windows():
    iso = "/mnt/windows.iso"
    img = make("windows", 10, iso, "0=Windows installer", "3=Ana", "7=1")
    print(mounted(img, 1, "ls -la . sources/*.swm; cat autounattend.xml; wimverify sources/install.swm --ref='sources/install*.swm' | tail -3"))
    both(img, "windows-mbr", 300, "Language to install", "Select language", "Windows Setup", "Time and currency")
    v = VM([make("gpt", 10, iso, "0=Windows installer", "1=New PCs")], name="windows-gpt")
    v.see(300, "Language to install", "Select language", "Windows Setup", "Time and currency"); v.stop()

def prove():
    img = "/mnt/prove.img"
    sh(f"sudo truncate -s 300M {img}; sudo chmod 666 {img}")
    dev = sh(f"sudo losetup -fP --show {img}")
    assert "All 300.0 MB work" in sh(f"sudo target/release/examples/usb {dev[5:]} prove"), "a good drive was not recognised"

if __name__ == "__main__": globals()[sys.argv[1]]()
