"""Installs Windows in a virtual machine from a drive that RustyDisk made, tests RustyDisk inside it, and starts what it
made there. With "old", on a PC that starts the old way. Only for GitHub's own machines. The folder t holds the Windows
programs."""
import os, sys, time, traceback
sys.path.insert(0, os.path.dirname(__file__))
from vm import VM
from boot import gone, make, mounted, sh

DESKTOP = ("recycle bin", "search")
HELD = "C:\\t\\"
failed = []

def stage(work, *args):
    """A failure is written down, and the stages that do not need this one still run."""
    print(f"\n##### {work.__name__}", flush=True)
    t = time.time()
    try: work(*args); ok = True
    except (Exception, SystemExit): traceback.print_exc(); failed.append(work.__name__); ok = False
    print(f"##### {work.__name__}: {'ok' if ok else 'FAILED'} after {time.time() - t:.0f} s; free {sh('df -h --output=avail / | tail -1')}", flush=True)
    return ok

def click(v, *words):
    return any(v.click_text(w) for w in words)

def drive(v, seconds, goal, rules):
    """Answers each known screen until the goal is there."""
    start = time.time(); end, last, noted = start + seconds, None, 0
    while time.time() < end:
        if v.p.poll() is not None: raise SystemExit(f"{v.stopped()} while installing or starting Windows")
        # On a small screen the questions take two lines.
        t = " ".join(v.text().lower().split())
        # The key wakes a screen that was turned off, and the button goes on from a page that could not be read.
        if time.time() - noted > 180: noted = time.time(); v.shot("so-far"); v.key("shift"); main_button(v); print(f"{v.name}, {int(noted - start)} s:", t[:100], flush=True)
        if any(g in t for g in goal) and not any(r[0] in t for r in rules):
            v.shot("goal"); return
        for words, answer in rules:
            if words in t:
                if last != words: v.shot(words.replace(" ", "-")[:30]); print(f"{v.name}: {words}", flush=True)
                last = words
                answer(v); break
        time.sleep(3)
    v.shot("gave-up")
    raise SystemExit(f"{v.name}: gave up. The screen says:\n{v.text()}")

def main_button(v):
    """White on blue is hard to read, but the main button of these pages is the only thing this blue at the bottom."""
    p = v.pixels()
    blue = [(x, y) for y in range(p.height // 2, p.height, 2) for x in range(p.width // 2, p.width, 2) if all(abs(a - b) < 9 for a, b in zip(p.getpixel((x, y)), (0, 103, 192)))]
    if len(blue) > 300: v.click(*(sorted(n)[len(n) // 2] for n in zip(*blue)))

def next_(v):
    if not click(v, "Next"): v.key("alt", "n")

SETUP = [
    ("select language settings", next_), ("select keyboard settings", next_),
    ("select setup option", lambda v: (click(v, "agree everything"), time.sleep(1), next_(v))),
    ("product key", lambda v: click(v, "don't have a product key", "I don't have", "have a product key")),
    ("select image", next_), ("applicable notices", lambda v: click(v, "Accept") or v.key("alt", "a")),
    ("select location to install", next_), ("ready to install", lambda v: click(v, "Install") or v.key("alt", "i")),
]
OOBE = [
    ("right country or region", lambda v: click(v, "Yes") or v.key("ret")), ("right keyboard layout", lambda v: click(v, "Yes") or v.key("ret")),
    ("second keyboard layout", main_button), ("connect you to a network", lambda v: click(v, "I don't have internet", "don't have internet")),
    ("name your", lambda v: click(v, "Skip for now", "Skip")), ("continue with limited setup", lambda v: click(v, "Continue with limited setup")),
    ("review the license", main_button), ("choose privacy settings", main_button),
    # The older pages, which Windows sometimes shows instead.
    ("home country", next_), ("legal stuff", lambda v: click(v, "Accept")),
]
disk = lambda name, gb: sh(f"rm -f /mnt/{name}.img; truncate -s {gb}G /mnt/{name}.img; echo /mnt/{name}.img")

def install(uefi=True):
    usb = make("usb", 10, "/mnt/windows.iso", "0=Windows installer", "3=Ana", "7=1")
    # Some of GitHub's machines freeze in the middle, whatever runs on them, so there is a second chance.
    for chance in (1, 2):
        # No TPM, no Secure Boot: Windows 11 refuses such a PC unless the options on the drive work.
        v = VM([usb, disk("c", 34)], uefi=uefi, name=f"install-{chance}", first=int(uefi), memory=6144)
        try:
            # An old PC does not go on to the USB drive when the disk is still empty, so it is picked for the first start only.
            if not uefi: v.see(300, "select language"); v.start_from(1)
            drive(v, 2700, DESKTOP, SETUP + OOBE); break
        except SystemExit:
            if chance == 2: raise
            traceback.print_exc()
    time.sleep(20); off(v)
    sh(f"sudo rm -f {usb}")

def run(v, words, admin=True):
    """Types into the Run box."""
    v.key("meta_l", "r"); time.sleep(3)
    v.type(words)
    if admin:
        v.key("ctrl", "shift", "ret")
        v.see(60, "allow this app", "make changes"); v.key("alt", "y")
    else: v.key("ret")
    time.sleep(4)

def off(v):
    run(v, "shutdown /s /f /t 0", admin=False)
    assert gone(v, 180), "it did not turn off"

def tools():
    """A disk with the ISO and the test programs."""
    img = disk("tools", 10)
    sh(f"echo 'label: gpt\n,,EBD0A0A2-B9E5-4433-87C0-68B6B72699C7' | sfdisk -q {img}")
    dev = sh(f"sudo losetup -fP --show {img}")
    sh(f"sudo mkfs.ntfs -Q -L TOOLS {dev}p1 && mkdir -p /tmp/tools && sudo mount {dev}p1 /tmp/tools && sudo cp -r t /tmp/tools/t")
    test = lambda n, exe, args: f"{exe} {args} > {n}.log 2>&1\ncall :done {n} %errorlevel%\n"
    open("/tmp/go.cmd", "w", newline="\r\n").write("@echo off\npowercfg /change monitor-timeout-ac 0\npowercfg /change standby-timeout-ac 0\nxcopy /e /q /y %~d0\\t C:\\t\\\ncd /d C:\\t\n"
        + test("machine", "machine.exe", "--ignored --skip to_gpt --test-threads=1 --nocapture")
        + test("vhd", "vhd.exe", "--ignored --skip stress --test-threads=1 --nocapture")
        + test("installer", "usb.exe", '"disk 2" %~d0\\windows.iso "0=Windows installer" "1=New PCs"')
        + test("portable", "usb.exe", '"disk 3" %~d0\\windows.iso "0=Runs from" "1=Old and new" "3=Ana" "7=1"')
        + "echo RESULT all 0 > COM1\ngoto :eof\n:done\ntype %1.log > COM1\necho RESULT %1 %2 > COM1\n")
    sh(f"sudo cp /tmp/go.cmd /tmp/tools/ && sudo cp /mnt/windows.iso /tmp/tools/ && sudo umount /tmp/tools && sudo losetup -d {dev} && rm /mnt/windows.iso")

def inside():
    v = VM(["/mnt/c.img", disk("rescue", 4), disk("installer", 10), disk("portable", 34), "/mnt/tools.img"], name="inside", usb=False, memory=6144)
    v.see(400, *DESKTOP); time.sleep(20)
    run(v, "cmd"); v.type("D:\\go.cmd\n")
    log, seen, end = f"/tmp/{v.name}.serial", 0, time.time() + 3600
    results = {}
    while time.time() < end and "all" not in results:
        time.sleep(5)
        text = open(log, errors="replace").read()
        if len(text) > seen: print(text[seen:], end="", flush=True); seen = len(text)
        results = dict(l.split()[1:3] for l in text.splitlines() if l.startswith("RESULT ") and len(l.split()) == 3)
    v.shot("tests"); print(results)
    stage(window, v)
    off(v)
    assert len(results) == 5 and all(r == "0" for r in results.values()), f"results: {results}"

def window(v):
    """The app itself, as a person would use it."""
    v.type(HELD + "debug\\rustydisk.exe\n")
    v.see(60, "Pick a disk or partition")
    print("the bottom of the window is", "visible" if "coffee" in v.text().lower() else "NOT READABLE, look at the picture")
    for words in ("Health", "Drive health"): assert click(v, words), words; time.sleep(6); v.shot(words)
    v.see(60, "Healthy", "temperature")
    assert click(v, "Boot"); time.sleep(2); assert click(v, "Make rescue USB")
    v.see(20, "own recovery system"); v.key("ret")
    apply(v)

def apply(v):
    v.see(20, "Waiting for Apply")
    # The button is on the line of these words, below the right end of Refresh.
    v.click(v.where("Refresh")[0][0], v.where("Waiting for Apply")[0][1])
    for _ in range(4):
        time.sleep(2); t = v.text().lower()
        # Cancel has the focus here, so that Enter alone erases nothing.
        if "erase this disk" in t: v.shot("erase"); v.key("shift", "tab"); v.key("ret")
        # The titles of the rescue USB are hard to read, so what is under them counts too.
        elif any(w in t for w in ("apply these changes", "when finished", "files are kept")): v.shot("apply"); v.key("ret"); break
    else: v.shot("not-asked"); raise SystemExit(f"{v.name}: nothing asked to apply. The screen says:\n{v.text()}")
    time.sleep(3); v.shot("working")
    if v.see(900, "All changes were made", "finished changes were removed") != "All changes were made": raise SystemExit(f"{v.name}: it refused or failed. The screen says:\n{v.text()}")

def installer():
    v = VM(["/mnt/installer.img"], name="made-installer", snapshot=True)
    v.see(300, "Select language"); v.stop()

def rescue():
    """Windows that cannot start any more is repaired from the rescue USB."""
    dev = sh("sudo losetup -fP --show /mnt/c.img")
    sh(f"mkdir -p /tmp/esp; sudo mount {dev}p1 /tmp/esp && sudo rm -rf /tmp/esp/EFI/Microsoft /tmp/esp/EFI/Boot; ls -R /tmp/esp; sudo umount /tmp/esp")
    # HIBR at the start: asleep, not shut down.
    sh(f"sudo mount -o ro {dev}p3 /tmp/esp && sudo head -c 32 /tmp/esp/hiberfil.sys | xxd; sudo umount /tmp/esp; sudo losetup -d {dev}")
    v = VM(["/mnt/c.img"], name="broken", usb=False, snapshot=True)
    v.see(120, "Shell>", "No bootable", "not found", "PXE"); v.stop()
    v = VM(["/mnt/rescue.img", "/mnt/c.img"], name="rescue")
    v.see(300, "Pick a disk or partition"); time.sleep(3)
    assert click(v, "Boot"); time.sleep(2); assert click(v, "Repair startup files")
    v.see(20, "Pick the drive Windows is on"); v.key("c"); time.sleep(1); v.shot("drive"); v.key("ret")
    apply(v); v.key("ret"); time.sleep(20); v.stop() # until everything is really on the disk
    v = VM(["/mnt/c.img"], name="repaired", usb=False, snapshot=True)
    v.see(400, *DESKTOP); v.stop()

def change():
    """The drive of Windows is made smaller from the rescue USB, and Windows still starts."""
    v = VM(["/mnt/rescue.img", "/mnt/c.img"], name="change")
    v.see(300, "Pick a disk or partition"); time.sleep(3)
    assert click(v, "33.1 GB"); time.sleep(2); assert click(v, "Resize")
    v.see(20, "New size"); v.key("ctrl", "a"); v.type("33000"); v.shot("size"); v.key("ret")
    apply(v); v.key("ret"); time.sleep(20); v.stop()
    v = VM(["/mnt/c.img"], name="changed", usb=False)
    v.see(400, *DESKTOP); v.stop()

def portable():
    try:
        # The machines freeze here too, so it may be turned off and on once, as a person would do.
        for chance in (1, 2):
            v = VM(["/mnt/portable.img"], name=f"portable-uefi-{chance}")
            try: drive(v, 1800, DESKTOP, OOBE); break
            except SystemExit:
                if chance == 2: raise
                traceback.print_exc()
        time.sleep(20); off(v)
    except SystemExit:
        # What Windows itself wrote down about its first start.
        v.stop(); dev = sh("sudo losetup -rfP --show /mnt/portable.img")
        sh(f"mkdir -p /tmp/to; sudo mount -o ro {dev}p2 /tmp/to; cd /tmp/to/Windows/Panther; sudo ls -lt . UnattendGC; sudo tail -n 60 setupact.log setuperr.log UnattendGC/setupact.log UnattendGC/setuperr.log | cut -c1-220; cd /; sudo umount /tmp/to")
        raise

def to_gpt(name):
    disks = [f"/mnt/{name}.img", "/mnt/tools.img"]
    # Windows on a USB drive leaves the disks inside a PC alone, so the tools come on USB.
    v = VM(disks, name=f"{name}-bios", uefi=False, usb=1)
    drive(v, 1200, DESKTOP, OOBE); time.sleep(15)
    run(v, "cmd"); v.type("for %d in (D E F G) do if exist %d:\\t\\machine.exe %d:\\t\\machine.exe --ignored to_gpt --nocapture > COM1 2>&1\n")
    end = time.time() + 300
    while time.time() < end and "test result" not in (text := open(f"/tmp/{v.name}.serial", errors="replace").read()): time.sleep(3)
    print(text); v.shot("converted"); off(v)
    assert "1 passed" in text
    v = VM(disks[:1], name=f"{name}-gpt", usb=False)
    drive(v, 1200, DESKTOP, OOBE); v.stop()

if "old" in sys.argv:
    if stage(install, False) and stage(tools): stage(to_gpt, "c")
elif stage(install) and stage(tools):
    stage(inside)
    stage(installer); stage(rescue); stage(change)
    if stage(portable): stage(to_gpt, "portable")
sys.exit(f"failed: {failed}" if failed else 0)
