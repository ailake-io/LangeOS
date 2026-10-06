"""VirtualBox scenarios: boot an ISO, install, reboot into the installed system.
usage: TD=/tmp/vb-x python3 vbox.py KIND FIRMWARE      KIND = server|desktop|gaming     FIRMWARE = bios|efi
ISO: $ISO_DIR/langeos-KIND.iso (default /tmp/imgout). Needs VBoxManage. Drives the guest through a serial socket
(the live system and the installed one both run a getty on ttyS0) and looks at the screen with screenshotpng."""
import sys,os,subprocess,time,socket
exec(open(os.path.join(os.path.dirname(os.path.abspath(__file__)),'vmlib.py')).read())
KIND,FW=sys.argv[1],sys.argv[2]; NAME=f"langeos-{KIND}-{FW}"; ISO=os.path.join(os.environ.get('ISO_DIR','/tmp/imgout'),f"langeos-{KIND}.iso")
MEM={'server':1024,'desktop':2048,'gaming':4096}[KIND]; DISK={'server':10,'desktop':20,'gaming':40}[KIND]
SOCK=f"{D}/{NAME}.sock"; VDI=f"{D}/{NAME}.vdi"
def vb(*a,check=True):
    r=subprocess.run(['VBoxManage',*a],capture_output=True,text=True)
    if check and r.returncode: raise SystemExit("VBoxManage %s failed: %s"%(' '.join(a[:3]),(r.stdout+r.stderr)[-300:]))
    return r.stdout
def vm_create():
    subprocess.run(['VBoxManage','controlvm',NAME,'poweroff'],capture_output=True); time.sleep(2)
    subprocess.run(['VBoxManage','unregistervm',NAME,'--delete'],capture_output=True)
    for f in (VDI,SOCK):
        if os.path.exists(f): os.remove(f)
    vb('createvm','--name',NAME,'--ostype','Linux26_64','--register','--basefolder',D)
    vb('modifyvm',NAME,'--memory',str(MEM),'--vram','128','--cpus','2','--graphicscontroller','vmsvga','--firmware',FW,'--nic1','nat','--nictype1','82540EM',
       '--audio-enabled','on','--audio-controller','hda','--audio-driver','none','--usbxhci','on','--mouse','usbtablet','--boot1','dvd','--boot2','disk','--boot3','none','--boot4','none',
       '--uart1','0x3F8','4','--uart-mode1','server',SOCK,'--rtcuseutc','on','--ioapic','on','--pae','on')
    vb('storagectl',NAME,'--name','SATA','--add','sata','--controller','IntelAhci')
    vb('createmedium','disk','--filename',VDI,'--size',str(DISK*1024),'--format','VDI')
    vb('storageattach',NAME,'--storagectl','SATA','--port','0','--device','0','--type','hdd','--medium',VDI)
    vb('storageattach',NAME,'--storagectl','SATA','--port','1','--device','0','--type','dvddrive','--medium',ISO)
def vm_start():
    vb('startvm',NAME,'--type','headless'); 
    for _ in range(40):
        if os.path.exists(SOCK): break
        time.sleep(1)
    global s
    s=socket.socket(socket.AF_UNIX); s.connect(SOCK); s.settimeout(0.5)
def vm_shot(n): vb('controlvm',NAME,'screenshotpng',f"{D}/{n}.png"); time.sleep(1)
def vm_keys(t): vb('controlvm',NAME,'keyboardputstring',t)
def vm_stop():
    subprocess.run(['VBoxManage','controlvm',NAME,'poweroff'],capture_output=True); time.sleep(4)
def vm_eject(): vb('storageattach',NAME,'--storagectl','SATA','--port','1','--device','0','--type','dvddrive','--medium','emptydrive')
os.makedirs(D,exist_ok=True)
log(f"== {NAME}: VM {MEM} MB, disco {DISK} GB, firmware {FW}")
vm_create(); vm_start()
wizard("vbuser"); login("vbuser"); vm_shot("1-live")
log("live ok; console no VGA capturada em 1-live.png")
send(f"doas lange-install --fs ext4 --edition {KIND} /dev/sda\n"); until("password:",20); send("Test1234!\n")
until("confirm",30); send("/dev/sda\n"); until("Encrypt",30); send("n\n")
r=until("Installed\\.|rror:",3600); log("install:", [l for l in r.split("\n") if "Installed" in l or "Steam" in l or "rror" in l][-3:])
run("doas sync; doas poweroff",20); time.sleep(10); vm_stop(); vm_eject()
log("== boot do sistema instalado")
vm_start(); wizard("vbadmin"); login("vbadmin"); vm_shot("2-installed")
log("uname:",run("uname -r",20,False).split("\n")[1]); log("audit:",run("doas lange-audit 2>&1 | tail -2",90)[-150:].replace("\n"," | "))
if KIND!="server":
    vm_shot("3-before-gui"); vm_keys("vbadmin\n"); time.sleep(3); vm_keys("Test1234!\n"); time.sleep(45); vm_shot("4-session")
    log("sessao grafica capturada em 4-session.png (VMSVGA)")
    if KIND=="gaming": log("steam:",run("lange-gaming-setup --status; flatpak list --system --columns=application | head -2",40,False).split("\n")[1:3])
log("VBOX-FIM",NAME)
vm_stop()
