"""Helpers to drive LangeOS in QEMU (serial console + monitor keyboard): used by the scenario scripts here.
Needs qemu-system-x86_64, OVMF (/usr/share/OVMF), swtpm (for TPM scenarios), python3. Working dir: $TD (default /tmp/vmtest)."""
import socket,time,re,subprocess,os,shutil
D=os.environ.get('TD','/tmp/vmtest'); os.makedirs(D+'/tpm',exist_ok=True); procs=[]
def start(iso,tag,uefi=True,tpm=True,mem=1536,smp=2,audio=False,fixture=None,network=True):
    for p in procs:
        p.terminate()
        try: p.wait(15)
        except Exception: p.kill()
    procs.clear()
    ser=f'{D}/ser-{tag}.sock'; mon=f'{D}/mon-{tag}.sock'; ts=f'{D}/tpm/sock-{tag}'
    if tpm:
        procs.append(subprocess.Popen(['swtpm','socket','--tpm2','--tpmstate',f'dir={D}/tpm','--ctrl',f'type=unixio,path={ts}','--flags','not-need-init,startup-clear'],stdout=subprocess.DEVNULL,stderr=subprocess.DEVNULL)); time.sleep(1)
    accel = ['-accel', 'tcg'] if os.environ.get('QEMU_ACCEL') == 'tcg' else ['-enable-kvm', '-cpu', 'host']
    a=['qemu-system-x86_64', *accel, '-m',str(mem),'-smp',str(smp),'-device','virtio-vga','-display','none','-serial',f'unix:{ser},server,nowait','-monitor',f'unix:{mon},server,nowait','-drive',f'file={D}/disk.qcow2,if=virtio','-nic','user' if network else 'none']
    if audio: a+=['-audiodev','none,id=audio0','-device','ich9-intel-hda','-device','hda-duplex,audiodev=audio0']
    if uefi: a+=['-machine','q35,smm=on','-global','driver=cfi.pflash01,property=secure,value=on','-drive','if=pflash,format=raw,unit=0,file=/usr/share/OVMF/OVMF_CODE_4M.secboot.fd,readonly=on','-drive',f'if=pflash,format=raw,unit=1,file={D}/vars.fd']
    if tpm: a+=['-chardev',f'socket,id=chrtpm,path={ts}','-tpmdev','emulator,id=tpm0,chardev=chrtpm','-device','tpm-crb,tpmdev=tpm0']
    if iso: a+=['-cdrom',iso,'-boot','d']
    if fixture:
        a+=['-drive',f'if=virtio,index=1,format=raw,readonly=on,file={fixture}']
    started=time.monotonic()
    procs.append(subprocess.Popen(a,stdout=subprocess.DEVNULL,stderr=subprocess.DEVNULL)); time.sleep(3)
    global s,m
    s=socket.socket(socket.AF_UNIX); s.connect(ser); s.settimeout(0.5)
    m=socket.socket(socket.AF_UNIX); m.connect(mon); m.settimeout(1)
    return started
def fresh_disk(size='6G',vars_src='/usr/share/OVMF/OVMF_VARS_4M.fd'):
    shutil.copy(vars_src,D+'/vars.fd'); subprocess.run(['qemu-img','create','-f','qcow2',D+'/disk.qcow2',size],stdout=subprocess.DEVNULL)
def rd(t):
    end=time.time()+t;b=b""
    while time.time()<end:
        try:
            d=s.recv(65536)
            if d:b+=d
        except Exception:pass
    output = re.sub(r'\x1b\[[0-9;?]*[a-zA-Z]','',b.decode(errors="replace")).replace("\r","")
    serial_log = os.environ.get("QEMU_SERIAL_LOG")
    if serial_log and output:
        with open(serial_log, "a", encoding="utf-8") as log_file:
            log_file.write(output)
    return output
def until(pat,t=200):
    end=time.time()+t;b=""
    while time.time()<end:
        b+=rd(1)
        if re.search(pat,b): return b
    return b+"\n[TIMEOUT %s]"%pat
def hit(r,p="login:"): return p in r and "[TIMEOUT" not in r
def send(x): s.sendall(x.encode())
def hmp(c):
    m.sendall(c.encode()+b"\n"); time.sleep(0.1)
    try: m.recv(65536)
    except Exception: pass
def shot(n): hmp("screendump %s/%s.ppm"%(D,n)); time.sleep(2)
KEYS={"\n":"ret"," ":"spc","-":"minus",".":"dot","/":"slash","_":"shift-minus","!":"shift-1"}
def typ(t):
    for ch in t:
        if ch in KEYS: hmp("sendkey "+KEYS[ch])
        elif ch.isupper(): hmp("sendkey shift-"+ch.lower())
        else: hmp("sendkey "+ch)
def log(*a): print(*a,flush=True)
def wizard(u):
    until("setup. Press Enter",300); send("\n"); until("Username",20); send(u+"\n"); time.sleep(1); send("Test1234!\n"); time.sleep(1); send("Test1234!\n"); time.sleep(3); send("\n"); time.sleep(2); send("\n"); time.sleep(2); send("\n")
def login(u):
    until("login:",300); send(u+"\n"); until("Password:",20); send("Test1234!\n"); until(r"\$ $",30)
def run(c,t=120,pw=True):
    send(c+" ; echo @@DO\"\"NE@@\n")
    end=time.time()+t; out=""; sent=False
    while time.time()<end:
        out+=rd(1)
        if pw and not sent and re.search(r"password:",out): send("Test1234!\n"); sent=True
        if "@@DONE@@" in out: return out
    return out+"\n[TIMEOUT]"
PASS="LukS-Pass-123\n"
def kill_all():
    for p in procs: p.terminate()
