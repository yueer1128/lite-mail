"""Windows integration check with a disposable TLS IMAP server and profile.
Requires Cargo, Python 3.12+, cryptography, websocket-client and psutil.
"""
import base64
import ctypes
from contextlib import closing
import json
import os
from pathlib import Path
import socket
import sqlite3
import subprocess
import shutil
import ssl
import threading
import socketserver
from datetime import datetime, timedelta, timezone
from ipaddress import ip_address
import tempfile
import time
import urllib.request

import psutil
import websocket
from cryptography import x509
from cryptography.hazmat.primitives import hashes, serialization
from cryptography.hazmat.primitives.asymmetric import ec

root = Path(__file__).resolve().parents[2]

def build_fixture(case):
    # Compile a separate test binary. Production never trusts test certificates
    # or consults the fixture credential provider.
    key = ec.generate_private_key(ec.SECP256R1())
    name = x509.Name([x509.NameAttribute(x509.NameOID.COMMON_NAME, 'localhost')])
    now = datetime.now(timezone.utc)
    cert = (x509.CertificateBuilder().subject_name(name).issuer_name(name)
            .public_key(key.public_key()).serial_number(x509.random_serial_number())
            .not_valid_before(now-timedelta(minutes=1)).not_valid_after(now+timedelta(hours=1))
            .add_extension(x509.SubjectAlternativeName([x509.IPAddress(ip_address('127.0.0.1'))]), False)
            .sign(key, hashes.SHA256()))
    (case/'cert.der').write_bytes(cert.public_bytes(serialization.Encoding.DER))
    (case/'cert.pem').write_bytes(cert.public_bytes(serialization.Encoding.PEM))
    (case/'key.pem').write_bytes(key.private_bytes(serialization.Encoding.PEM,
        serialization.PrivateFormat.PKCS8, serialization.NoEncryption()))
    for package in ('backend','desktop'):
        shutil.copytree(root/package, case/package,
                        ignore=shutil.ignore_patterns('target','tests','gen','examples'))
    def replace(file, before, after):
        path=case/file
        data=path.read_text(encoding='utf8')
        assert data.count(before)==1, file
        path.write_text(data.replace(before,after),encoding='utf8')
    for file in ('desktop/Cargo.toml','desktop/Cargo.lock'):
        replace(file,'name = "lite-mail-desktop"','name = "lite-mail-traycheck"')
    replace('backend/src/lib.rs','let roots =\n            rustls::RootCertStore::from_iter(webpki_roots::TLS_SERVER_ROOTS.iter().cloned());',
            'let mut roots=rustls::RootCertStore::empty(); roots.add(rustls::pki_types::CertificateDer::from(include_bytes!("../../cert.der").to_vec())).unwrap();')
    replace('backend/src/accounts.rs','entry(key)?\n            .get_password()',
            'if key.starts_with("fixture"){return Ok(Zeroizing::new("dummy".into()));}\n        entry(key)?.get_password()')
    replace('desktop/src/tray.rs','previous = Some(n);',
            'eprintln!("tray-count={n}"); previous = Some(n);')
    replace('desktop/src/tray.rs','blanked = !blanked;',
            'blanked = !blanked; eprintln!("tray-blank={blanked}");')
    replace('desktop/src/tray.rs','blanked = false;\n                }',
            'blanked = false; eprintln!("tray-blank=false");\n                }')
    target=root/'desktop/target'
    subprocess.run(['cargo','build','--locked','--offline','--target-dir',target],
                   cwd=case/'desktop',check=True)
    return target/'debug/lite-mail-traycheck.exe'

total=1
read_through=1
seen_writes=[]
class Imap(socketserver.StreamRequestHandler):
 def handle(self):
    self.wfile.write(b'* OK ready\r\n')
    for line in self.rfile:
        tag,cmd=line.decode().strip().split(' ',1)
        verb=cmd.split()[0]
        print(verb,flush=True)
        r=''
        if verb=='LIST':r='* LIST () "/" "INBOX"\r\n'
        if verb in ('EXAMINE','SELECT'):r=f'* FLAGS (\\Seen)\r\n* {total} EXISTS\r\n* 0 RECENT\r\n* OK [UIDVALIDITY 1] valid\r\n'
        if verb=='FETCH':
            for i in range(1,total+1):
                r+=f'* {i} FETCH (UID {i} FLAGS ({"\\Seen" if i<=read_through else ""}) INTERNALDATE "01-Jan-2024 12:00:00 +0000" RFC822.SIZE 85 ENVELOPE (NIL "Project update {i}" (("GitHub" NIL "a" "example.test")) NIL NIL NIL NIL NIL NIL NIL))\r\n'
        if verb=='UID':
            uid=int(cmd.split()[2])
            body='Local preview ' + 'sample '*20
            header='Subject: Project update\r\n\r\n'
            if cmd==f'UID STORE {uid} +FLAGS.SILENT (\\Seen)':
                seen_writes.append(uid)
            elif cmd==f'UID FETCH {uid} (UID FLAGS)' and uid in seen_writes:
                r=f'* {uid} FETCH (UID {uid} FLAGS (\\Seen))\r\n'
            elif 'BODYSTRUCTURE' in cmd:
                r=f'* {uid} FETCH (UID {uid} BODYSTRUCTURE ("TEXT" "PLAIN" ("CHARSET" "utf-8") NIL NIL "8BIT" {len(body)} 1) BODY[HEADER] {{{len(header)}}}\r\n{header})\r\n'
            elif 'BODY.PEEK[1]' in cmd:
                r=f'* {uid} FETCH (UID {uid} BODY[1] {{{len(body)}}}\r\n{body})\r\n'
            else:
                break
        self.wfile.write((r+tag+' OK done\r\n').encode())
def seed(folder):
    folder.mkdir(parents=True)
    with closing(sqlite3.connect(folder / 'mail.sqlite3')) as db, db:
        db.executescript((root/'backend/src/schema.sql').read_text())
        for n in [1,2]:
            db.execute("INSERT INTO accounts VALUES(?,?,?,?,?,?,?,?,?,?)",(n,f'team{n}@example.test','local','127.0.0.1',server.server_address[1],'127.0.0.1',1,'direct',1,f'fixture{n}'))
        # A large historical mailbox must update the tooltip without spawning a toast.
        db.execute("INSERT INTO folders VALUES(1,'INBOX',9,1770000000)")
        db.executemany("INSERT INTO messages VALUES(?,1,'INBOX',9,?,1770000000,'history','test',0,0,100)",
                       ((n,n) for n in range(1,1001)))

def run(folder):
    seed(folder/'Lite-Mail-Test/Lite-Mail')
    with socket.socket() as sock:
        sock.bind(('127.0.0.1',0))
        port=sock.getsockname()[1]
    env=dict(os.environ,LOCALAPPDATA=str(folder),WEBVIEW2_USER_DATA_FOLDER=str(folder/'webview'),
             WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS=f'--remote-debugging-port={port} --remote-debugging-address=127.0.0.1 --disable-background-networking')
    start=time.monotonic()
    log=folder/'tray.log'
    with log.open('wb') as output:
        proc=subprocess.Popen([exe],env=env,stderr=output,creationflags=subprocess.CREATE_NO_WINDOW)
    app=psutil.Process(proc.pid)
    opener=urllib.request.build_opener(urllib.request.ProxyHandler({}))
    try:
        while True:
            if proc.poll() is not None:
                raise RuntimeError(f'exit {proc.returncode}')
            if time.monotonic()-start>20:
                raise TimeoutError('WebView2 startup')
            try:
                targets=json.load(opener.open(f'http://127.0.0.1:{port}/json/list',timeout=.5))
                target=next(t for t in targets if t['type']=='page' and t['url'].startswith('http://tauri.localhost/'))
                break
            except (OSError,StopIteration):
                time.sleep(.025)
        ws=websocket.create_connection(target['webSocketDebuggerUrl'],timeout=8,suppress_origin=True)
        events=[]
        seq=0
        def call(method,**params):
            nonlocal seq
            seq+=1
            ws.send(json.dumps(dict(id=seq,method=method,params=params)))
            while True:
                answer=json.loads(ws.recv())
                if answer.get('id')==seq:
                    if 'error' in answer: raise RuntimeError(answer['error'])
                    return answer['result']
                if answer.get('method')=='Runtime.exceptionThrown':
                    print(answer['params']['exceptionDetails'],flush=True)
                if answer.get('method')=='Network.requestWillBeSent':
                    req=answer['params']['request']
                    if req['method']!='OPTIONS':events.append(req['url'])
        def js(code):
            response=call('Runtime.evaluate',expression=code,returnByValue=True,awaitPromise=True)
            if 'exceptionDetails' in response: raise RuntimeError(response['exceptionDetails'])
            return response['result'].get('value')
        def wait(expr):
            deadline=time.monotonic()+5
            while not js(expr):
                if time.monotonic()>deadline:
                    raise RuntimeError(js('document.body.innerText.slice(-250)'))
                time.sleep(.02)
        wait('document.body?.dataset.ready')
        global total,read_through
        u=ctypes.windll.user32
        def windows():
            wins={}
            def cb(hwnd,_):
                pid=ctypes.c_ulong()
                u.GetWindowThreadProcessId(hwnd,ctypes.byref(pid))
                if pid.value==proc.pid:
                    cls=ctypes.create_unicode_buffer(256)
                    title=ctypes.create_unicode_buffer(256)
                    u.GetClassNameW(hwnd,cls,256)
                    u.GetWindowTextW(hwnd,title,256)
                    wins[cls.value,title.value]=hwnd
                return True
            u.EnumWindows(ctypes.WINFUNCTYPE(ctypes.c_bool,ctypes.c_void_p,ctypes.c_void_p)(cb),0)
            return wins
        def target():
            return next((t for t in json.load(opener.open(f'http://127.0.0.1:{port}/json/list')) if 'toast.html' in t['url']),None)
        def until(f,t=6):
            deadline=time.monotonic()+t
            while not (v:=f()):
                if time.monotonic()>deadline:raise RuntimeError(windows())
                time.sleep(.04)
            return v
        print(windows())
        main=next(h for (c,n),h in windows().items() if n=='Lite Mail')
        tray=next(h for (c,n),h in windows().items() if c=='tray_icon_app')
        def count(n):
            def updated():
                lines=[s for s in log.read_bytes().splitlines() if s.startswith(b'tray-count=')]
                return lines and lines[-1]==f'tray-count={n}'.encode()
            until(updated)
            with closing(sqlite3.connect(folder/'Lite-Mail-Test/Lite-Mail/mail.sqlite3')) as db:
                assert db.execute("SELECT count(*) FROM messages WHERE folder='INBOX' AND seen=0").fetchone()==(n,)
        wait("document.querySelector('#sidebar .logo')?.naturalWidth === 192")
        assert js("Array.from(document.images).every(i=>i.naturalWidth && i.naturalWidth===i.naturalHeight && i.width===i.height)")
        def frames():
            return [line for line in log.read_bytes().splitlines() if line.startswith(b'tray-blank=')]
        def steady():
            until(lambda:frames() and frames()[-1]==b'tray-blank=false')
            n=len(frames())
            time.sleep(1.3)
            assert len(frames())==n
        count(1000)
        time.sleep(2.4)
        assert not target() and not frames()
        def menu(index):
            u.PostMessageW(tray,6002,0,0x205)
            popup=until(lambda:next((h for (c,n),h in windows().items() if c=='#32768'),None))
            hm=u.SendMessageW(popup,0x1e1,0,0)
            print('menu',hm,u.GetMenuItemCount(hm))
            assert u.GetMenuItemCount(hm)==3
            for i in range(3):
                title=ctypes.create_unicode_buffer(96)
                u.GetMenuStringW(hm,i,title,96,0x400)
                assert title.value==['打开 Lite-Mail','同步所有邮箱','退出 Lite-Mail'][i]
            command=u.GetMenuItemID(hm,index)
            u.PostMessageW(tray,31,0,0)
            until(lambda:not u.IsWindow(popup))
            u.PostMessageW(tray,273,command,0)
        def hide():
            js("$('winClose').click()")
            until(lambda:not u.IsWindowVisible(main))
        def refresh(id=1):
            return js("invoke('refresh',{account:'%d'})"%id)
        mainws=ws
        def toast():
            nonlocal ws
            t=until(target)
            ws=websocket.create_connection(t['webSocketDebuggerUrl'],timeout=8,suppress_origin=True)
            print(js("[document.readyState,document.body?.innerText,typeof invoke]"))
            wait("document.querySelector('#toast.visible .brand img')?.naturalWidth === 48")
            print(js('[document.body.innerText,innerWidth,innerHeight,screenX,screenY]'))
            time.sleep(.28)
            assert js(r"!document.querySelector('time') && !/刚刚|分钟前|\d+:\d+/.test(document.body.innerText)")
            assert js("screenX+innerWidth<=screen.availLeft+screen.availWidth+1 && screenY+innerHeight<=screen.availTop+screen.availHeight+1")
            assert js("innerWidth<=375 && innerHeight<=140 && $('initial').offsetWidth===34 && card.scrollWidth===card.clientWidth")
            return time.monotonic()-.28
        def screenshot(name):
            if os.environ.get('LITE_MAIL_CAPTURE_TOAST'):
                wait("getComputedStyle(card).opacity==='1'")
                (root/'.local'/name).write_bytes(base64.b64decode(call('Page.captureScreenshot')['data']))
        def gone(start):
            nonlocal ws
            until(lambda:not target(),10)
            print('destroyed',time.monotonic()-start)
            ws.close()
            ws=mainws
            return time.monotonic()-start
        refresh()
        refresh(2)
        count(0)
        time.sleep(2.4)
        assert not target()
        js("$('winMin').click()")
        until(lambda:u.IsIconic(main))
        u.PostMessageW(tray,6002,0,0x202)
        until(lambda:not u.IsIconic(main))
        hide()
        u.PostMessageW(tray,6002,0,0x202)
        until(lambda:u.IsWindowVisible(main))
        print('tray click passed')
        hide()
        menu(0)
        until(lambda:u.IsWindowVisible(main))
        hide()
        total=2
        js("invoke('schedule',{account:'1',minutes:0,startup:true,notify:false})")
        t=toast()
        count(1)
        assert frames()[:2]==[b'tray-blank=true',b'tray-blank=false']
        assert not u.IsWindowVisible(main)
        assert 4.6<gone(t)<6
        refresh()
        time.sleep(2.3)
        assert not target()
        read_through=2
        refresh()
        count(0)
        steady()
        read_through=1
        refresh()
        count(1)
        time.sleep(2.4)
        assert not target()
        total=3
        menu(1)
        t=toast()
        assert '3 封新邮件' in js('document.body.innerText')
        screenshot('compact-batch.png')
        count(4)
        assert 6.6<gone(t)<8
        total=4
        menu(1)
        t=toast()
        call('Input.dispatchMouseEvent',type='mouseMoved',x=90,y=82)
        js("$('summary').click()")
        wait("!$('items').hidden && $('items').children.length===2 && $('items').clientHeight>60 && innerHeight>=document.body.offsetHeight-1")
        # Expansion moves the window upward. Place the test pointer over a visible row.
        call('Input.dispatchMouseEvent',type='mouseMoved',x=110,y=125)
        wait("card.matches(':hover') && !timer")
        print("expanded",js("[innerHeight,$('items').clientHeight,card.matches(':hover')]"))
        time.sleep(7.3)
        assert target()
        print('hover retained',js('document.body.innerText'))
        js("$('items').firstChild.click()")
        gone(t)
        until(lambda:u.IsWindowVisible(main))
        wait("$('subject').textContent==='Project update 4'")
        wait("$('seen').textContent==='标为未读' && !pendingSeen.size")
        assert seen_writes==[4]
        steady()
        print('open and tray flash acknowledgement passed')
        total=5
        refresh()
        t=toast()
        call('Input.dispatchMouseEvent',type='mouseMoved',x=105,y=90)
        wait("card.matches(':hover') && !timer")
        time.sleep(2)
        call('Input.dispatchMouseEvent',type='mouseMoved',x=1,y=1)
        wait("!card.matches(':hover') && !!timer")
        print("resumed",js("remaining"),time.monotonic()-t)
        assert 6.6<gone(t)<8
        total=6
        refresh()
        t=toast()
        js("$('dismiss').click()")
        assert gone(t)<1
        total=7
        hide()
        refresh()
        with closing(sqlite3.connect(folder/'Lite-Mail-Test/Lite-Mail/mail.sqlite3')) as db:
            mid=db.execute("SELECT id FROM messages WHERE account=1 AND uid=7").fetchone()[0]
        js("invoke('body',{message:'%d',download:true})"%mid)
        t=toast()
        assert js("$('preview').textContent.startsWith('Local preview') && $('preview').textContent.length===100")
        screenshot('compact-single.png')
        js("$('summary').click()")
        gone(t)
        until(lambda:u.IsWindowVisible(main))
        wait("$('subject').textContent==='Project update 7' && $('text').textContent.includes('Local preview')")
        wait("$('seen').textContent==='标为未读' && !pendingSeen.size")
        assert seen_writes==[4,7]
        total=8
        refresh()
        toast()
        children=app.children(recursive=True)
        menu(2)
        assert proc.wait(5)==0
        assert not psutil.wait_procs(children,timeout=6)[1]
        assert not windows()
        print('PASS: tray, IMAP, notifications and shutdown')
    finally:
        if proc.poll() is None:proc.kill()
if __name__=='__main__':
    with tempfile.TemporaryDirectory(ignore_cleanup_errors=True) as tmp:
        case=Path(tmp)
        exe=build_fixture(case)
        ctx=ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER)
        ctx.load_cert_chain(case/'cert.pem',case/'key.pem')
        with socketserver.ThreadingTCPServer(('127.0.0.1',0),Imap) as server:
            server.socket=ctx.wrap_socket(server.socket,server_side=True)
            threading.Thread(target=server.serve_forever,daemon=True).start()
            try:
                run(case/'profile')
            finally:
                server.shutdown()
