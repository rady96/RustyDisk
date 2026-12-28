"""Starts a disk image in a virtual machine, looks at the screen and uses the mouse and keyboard. For tests."""
import json, os, re, shutil, socket, subprocess, sys, time

# Windows would start its own virtualization inside this one, which is very slow.
# The hv ones are what QEMU advises for Windows: without them it restarts or hangs on a busy machine.
CPU = "host,vmx=off,svm=off,hv_relaxed,hv_vapic,hv_spinlocks=0x1fff,hv_time"

class VM:
    last = None

    def __init__(self, disks, uefi=True, memory=4096, name="vm", extra=(), usb=True, snapshot=False, ps2=False, first=0):
        """`first` is the disk to start from. The others follow. `usb` is the disk on USB, if any: True for the first."""
        usb = 0 if usb is True else -1 if usb is False else usb
        self.name, self.n = name, 0
        sock = f"/tmp/{name}.qmp"
        if os.path.exists(sock): os.remove(sock)
        a = ["qemu-system-x86_64", "-machine", f"q35,accel=kvm,i8042={'on' if ps2 else 'off'}", "-cpu", CPU, "-smp", "3", "-m", str(memory), "-vga", "std", "-display", "none",
             "-nic", "none", "-qmp", f"unix:{sock},server,nowait", "-device", "qemu-xhci,id=x", "-serial", f"file:/tmp/{name}.serial"]
        self.ps2 = ps2
        if not ps2: a += ["-device", "usb-tablet", "-device", "usb-kbd"]
        if uefi:
            v = f"/tmp/{name}.vars"
            subprocess.run(["cp", "/usr/share/OVMF/OVMF_VARS_4M.fd", v], check=True)
            a += ["-drive", "if=pflash,format=raw,readonly=on,file=/usr/share/OVMF/OVMF_CODE_4M.fd", "-drive", f"if=pflash,format=raw,file={v}"]
        for i, d in enumerate(disks):
            order = 1 if i == first else i + 2
            a += ["-drive", f"if=none,id=d{i},format={'qcow2' if d.endswith('qcow2') else 'raw'},file={d},cache=unsafe,snapshot={'on' if snapshot else 'off'}"]
            a += ["-device", f"usb-storage,drive=d{i},removable=on,id=disk{i},bootindex={order}" if i == usb else f"ide-hd,drive=d{i},id=disk{i},bus=ide.{i},bootindex={order}"]
        # One that a failed stage left running still holds its disks.
        if VM.last and VM.last.poll() is None: VM.last.kill(); VM.last.wait()
        self.p = VM.last = subprocess.Popen(a + list(extra))
        for _ in range(100):
            try:
                self.s = socket.socket(socket.AF_UNIX); self.s.connect(sock); break
            except OSError: time.sleep(0.1)
        self.f = self.s.makefile("rw")
        self.f.readline(); self.do("qmp_capabilities")

    def do(self, what, **args):
        self.f.write(json.dumps({"execute": what, "arguments": args}) + "\n"); self.f.flush()
        while True:
            r = json.loads(self.f.readline())
            if "return" in r: return r["return"]
            if "error" in r: raise RuntimeError(r["error"])

    def start_from(self, disk):
        """The next start is from this disk."""
        self.do("qom-set", path=f"/machine/peripheral/disk{disk}", property="bootindex", value=0)

    def shot(self, tag):
        os.makedirs("pictures", exist_ok=True)
        path = f"pictures/{self.name}-{self.n:02}-{tag}.png"; self.n += 1
        self.do("screendump", filename=os.path.abspath(path), format="png")
        print("picture", path, flush=True)
        return path

    def pixels(self):
        from PIL import Image
        p = f"/tmp/{self.name}.png"
        self.do("screendump", filename=p, format="png")
        return Image.open(p).convert("RGB")

    def event(self, *e):
        self.do("input-send-event", events=list(e))

    def click(self, x, y, button="left"):
        """x and y are pixels on the screen."""
        if self.ps2:
            # Small steps, which Windows does not speed up. First into the top left corner.
            for _ in range(20): self.event(*({"type": "rel", "data": {"axis": a, "value": -120}} for a in "xy")); time.sleep(0.01)
            for n in range(0, max(x, y), 4):
                self.event(*({"type": "rel", "data": {"axis": a, "value": max(0, min(4, v - n))}} for a, v in (("x", x), ("y", y)))); time.sleep(0.005)
        else:
            w, h = self.pixels().size
            for ax, v, m in (("x", x, w), ("y", y, h)):
                self.event({"type": "abs", "data": {"axis": ax, "value": int(v * 32767 / m)}})
        time.sleep(0.3)
        for down in (True, False):
            self.event({"type": "btn", "data": {"button": button, "down": down}}); time.sleep(0.15)

    def key(self, *keys):
        self.do("send-key", keys=[{"type": "qcode", "data": k} for k in keys]); time.sleep(0.15)

    def text(self):
        """What is written on the screen."""
        return self.read(self.pixels())

    def read(self, p):
        # The taskbar is also read by itself: a busy wallpaper hides the words on it. Blue titles are clear in red only.
        return "\n".join(self.ocr(part) for part in (p, p.crop((0, p.height - 48, p.width, p.height)), p.getchannel("R")))

    def ocr(self, p):
        p.resize((p.width * 2, p.height * 2)).save(f"/tmp/{self.name}-read.png")
        return subprocess.run(["tesseract", f"/tmp/{self.name}-read.png", "-", "--psm", "11"], capture_output=True, text=True).stdout

    def see(self, seconds, *words):
        """Waits until one of the words is on the screen, and says which."""
        found = []
        def test():
            t = self.text().lower()
            # Small spaces between words are often missed.
            found[:] = [w for w in words if w.lower().replace(" ", "") in t.replace(" ", "")]
            return bool(found)
        if not self.wait(seconds, test, " or ".join(words)): raise SystemExit(f"{self.name}: never saw {words}. The screen says:\n{self.text()}")
        print(f"{self.name}: saw {found[0]!r}", flush=True)
        self.shot(re.sub("[^a-z0-9]+", "-", found[0].lower()))
        return found[0]

    def where(self, words):
        """Every place where these words are written. Small words are sometimes only read at another size."""
        for size in (2, 3, 4):
            found = self.at(words, size)
            if found: return found
        return []

    def at(self, words, size):
        p = self.pixels(); p.resize((p.width * size, p.height * size)).save(f"/tmp/{self.name}-read.png")
        rows = subprocess.run(["tesseract", f"/tmp/{self.name}-read.png", "-", "--psm", "11", "tsv"], capture_output=True, text=True).stdout.splitlines()[1:]
        rows = [r.split("\t") for r in rows]
        rows = [r for r in rows if len(r) == 12 and r[11].strip()]
        want, found = words.lower().split(), []
        for i in range(len(rows)):
            if [r[11].lower().strip(".,:") for r in rows[i:i + len(want)]] == [w.strip(".,:") for w in want]:
                r = rows[i]
                found.append(((int(r[6]) + int(r[8]) // 2) // size, (int(r[7]) + int(r[9]) // 2) // size))
        return found

    def click_text(self, words):
        """Clicks the first place where these words are written."""
        found = self.where(words)
        if found: self.click(*found[0])
        return bool(found)

    def type(self, text):
        special = {" ": "spc", "\\": "backslash", ".": "dot", ":": ("shift", "semicolon"), "-": "minus", "/": "slash", "\n": "ret", "_": ("shift", "minus"), "=": "equal", "&": ("shift", "7"), "\"": ("shift", "apostrophe"), ",": "comma", ";": "semicolon", ">": ("shift", "dot"), "|": ("shift", "backslash"), "%": ("shift", "5"), "(": ("shift", "9"), ")": ("shift", "0")}
        for c in text:
            k = special.get(c, ("shift", c.lower()) if c.isupper() else c)
            self.key(*((k,) if isinstance(k, str) else k))

    def wait(self, seconds, test, what):
        end = time.time() + seconds
        while time.time() < end:
            if self.p.poll() is not None: raise SystemExit(f"{self.stopped()} while waiting for {what}")
            if test(): return True
            time.sleep(2)
        self.shot("gave-up")
        return False

    def stopped(self):
        """Why it stopped by itself: what QEMU still said, or whether Linux ended it."""
        os.makedirs("pictures", exist_ok=True); shutil.copy(f"/tmp/{self.name}.png", f"pictures/{self.name}-last.png")
        kernel = subprocess.run("sudo dmesg | tail -n 15", shell=True, capture_output=True, text=True).stdout
        return f"{self.name}: the machine stopped with code {self.p.returncode}. It said:\n{self.f.read()[-1500:]}\n{kernel}\nThat was"

    def stop(self):
        self.p.kill(); self.p.wait()
