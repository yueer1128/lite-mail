"""Windows integration check. Run from repository root after cargo build --release.
Requires Python 3, websocket-client and psutil. Never point it at private data.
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
import sys
import tempfile
import time
import urllib.request

import psutil
import websocket

root = Path(__file__).resolve().parents[2]
exe = root / 'desktop/target/release/lite-mail-desktop.exe'
attack = """<img src="http://127.0.0.1:1/remote" onerror="window.pwned=1">
<style>body{background:url(http://127.0.0.1:1/css)}</style>
<script>window.pwned=1;window.__TAURI__.core.invoke('refresh')</script>
<form action="file:///C:/"><button>open</button></form>
<iframe src="http://127.0.0.1:1/"></iframe>"""

def seed(folder):
    folder.mkdir(parents=True)
    with closing(sqlite3.connect(folder / 'mail.sqlite3')) as db, db:
        db.executescript((root/'backend/src/schema.sql').read_text())
        for n in range(1,4):
            db.execute("INSERT INTO accounts(id,address,login,imap_host,imap_port,smtp_host,smtp_port,route,version,credential) VALUES(?,?,?,?,?,?,?,?,?,?)",
                       (n,f'team{n}@example.test','local','127.0.0.1',1,'127.0.0.1',1,'direct',1,f'fixture{n}'))
            db.execute("INSERT INTO folders VALUES(?,'INBOX',1,1770000000)",(n,))
        db.execute("INSERT INTO folders VALUES(1,'&XfJT0ZAB-',1,1770000000)")
        db.execute("INSERT INTO messages VALUES(5001,1,'&XfJT0ZAB-',1,7,1770000000,'folder-only','test',1,0,100)")
        for i in range(1,5001):
            title=['本周项目进度与下周安排','周五下午的设计评审','行程确认 · 上海','十二月工作简报','下一版发布计划'][i%5]
            sender=['林一','顾欣','周明远','许晨','张帆'][i%5]
            db.execute("INSERT INTO messages VALUES(?,?,'INBOX',1,?,?,?,?,?,?,?)",
                       (i,1+i%3,i,1770000000+i//3,title,sender,i%2,i%7==0,4096))
            if i>=4800 and i!=4951:
                db.execute("INSERT INTO bodies VALUES(?,?)",(i,attack if i==5000 else f'正文 {i}\n'+'a'*4080))

        if '--groups' in sys.argv:
            for i in range(4800,5001):
                text=['测试已完成，变更记录和构建结果已更新。','会议纪要已整理，请查看附件中的讨论记录。','请确认时间与地点，行程安排已更新。','本次更新包含本地搜索和阅读体验的改进。','已提交新的修改，等待评审。'][i%5]
                db.execute("UPDATE bodies SET plain=? WHERE message=?",(text,i))
            db.execute("UPDATE messages SET stamp=?+id WHERE folder='INBOX'",(int(time.time())-6000,))
            db.execute("UPDATE messages SET sender='GitHub <notify@example.test>' WHERE account=3 AND id>4500")
            db.execute("UPDATE messages SET sender='GitHub <other@example.test>' WHERE id=4999")
            db.execute("UPDATE messages SET sender='GitHub <notify@example.test>' WHERE id=4998")
            db.execute("UPDATE messages SET subject='[lite-mail] Review requested' WHERE id=5000")
            db.execute("UPDATE bodies SET plain='Review requested for the next release.' WHERE message=5000")

def exit_from_tray(proc):
    # WM_CLOSE now hides the window. Exercise the actual Win32 tray
    # callback and discover menu command IDs from this process only.
    user=ctypes.windll.user32
    def find_window(name):
        matches=[]
        def collect(hwnd,_):
            pid=ctypes.c_ulong()
            user.GetWindowThreadProcessId(hwnd,ctypes.byref(pid))
            if pid.value==proc.pid:
                cls=ctypes.create_unicode_buffer(96)
                user.GetClassNameW(hwnd,cls,96)
                if cls.value==name:matches.append(hwnd)
            return True
        user.EnumWindows(ctypes.WINFUNCTYPE(ctypes.c_bool,ctypes.c_void_p,ctypes.c_void_p)(collect),0)
        return next(iter(matches),None)
    tray=find_window('tray_icon_app')
    if tray:
        user.PostMessageW(tray,6002,0,0x205)  # tray-icon 0.27 WM_RBUTTONUP
        deadline=time.monotonic()+3
        while not (popup:=find_window('#32768')) and time.monotonic()<deadline:
            time.sleep(.03)
        if popup:
            menu=user.SendMessageW(popup,0x1e1,0,0)  # MN_GETHMENU
            command=user.GetMenuItemID(menu,2)
            user.PostMessageW(tray,0x1f,0,0)
            user.PostMessageW(tray,0x111,command,0)
    return bool(tray)

def run(folder,empty=False,recovery=False):
    if not empty and not recovery:
        seed(folder/'Lite-Mail-Test/Lite-Mail')
    with socket.socket() as sock:
        sock.bind(('127.0.0.1',0))
        port=sock.getsockname()[1]
    env=dict(os.environ,LOCALAPPDATA=str(folder),WEBVIEW2_USER_DATA_FOLDER=str(folder/'webview'),
             WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS=f'--remote-debugging-port={port} --remote-debugging-address=127.0.0.1 --disable-background-networking')
    start=time.monotonic()
    proc=subprocess.Popen([exe],env=env,creationflags=subprocess.CREATE_NO_WINDOW)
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
        def layout_check(editor=False):
            def visible(*ids):
                for key in ids:
                    assert js("""(()=>{
                      const b=document.getElementById('%s'),r=b.getBoundingClientRect();
                      return r.width>0 && r.left>=0 && r.right<=innerWidth+0.5 && r.top>=0 &&
                        r.bottom<=innerHeight && b.contains(document.elementFromPoint(r.x+r.width/2,r.y+r.height/2));
                    })()""" % key),(width,height,scale,key)
            def mail_actions():
                js("new Promise(r=>requestAnimationFrame(()=>requestAnimationFrame(()=>r(true))))")
                visible('winMin','winMax','winClose','reply','starred')
                overflow = js("!$('moreTools').hidden")
                if overflow:
                    visible('moreTools')
                    js("$('moreTools').click()")
                visible('starred','archive','trash','seen')
                if overflow:
                    js("$('toolMenu').hidePopover()")
            def viewport(w,h,dpr):
                call('Emulation.setDeviceMetricsOverride',width=w,height=h,deviceScaleFactor=dpr,mobile=False)
                js("new Promise(r=>requestAnimationFrame(()=>requestAnimationFrame(()=>r(true))))")
                assert js("document.documentElement.scrollWidth<=innerWidth")
            for width,height in [(1280,800),(1440,900)]:
                for scale in ([1,1.25,1.5] if editor else [1,1.25,1.5,1.75]):
                    viewport(round(width/scale),round(height/scale),scale)
                    if editor:
                        visible('send','close','attach','save')
                        continue
                    if js("document.body.classList.contains('collapsed')"):
                        visible('expand')
                        js("$('expand').click()")
                    if js("document.body.matches('.single.reading')"):
                        js("$('back').click()")
                    visible('appSettings','drafts','fileCenter','write','add','refresh')
                    js("$('appSettings').click();$('automatic').click()")
                    visible('autoSeen','autoSave','autoCancel')
                    js("$('autoCancel').click()")
                    visible('appSettings')
                    js("$('appSettings').click()")
                    visible('settings','automatic','groupSettings','resetLayout','appearanceDone')
                    js("$('appearanceDone').click()")
                    js("$('add').click()")
                    visible('cancel','save')
                    js("$('cancel').click();$('appSettings').click();$('settings').click()")
                    visible('apply','probe','dismiss','clearBodies')
                    js("$('mode').value='socks5';$('mode').dispatchEvent(new Event('change'))")
                    visible('apply','probe','dismiss')
                    js("$('mode').value='direct';$('mode').dispatchEvent(new Event('change'));$('dismiss').click()")
                    js("document.querySelector('.row').click()")
                    for mode in ['light','dark']:
                        js("document.documentElement.dataset.theme='%s'" % mode)
                        mail_actions()
            if editor:
                viewport(570,450,1)
                js("""$('attachments').append(document.createElement('button'));
                      $('attachments').firstChild.textContent='文件'.repeat(100)+'.pdf'""")
                js("$('extra').click()")
                visible('send','close','attach')
                assert js("$('attachments').scrollWidth===$('attachments').clientWidth")
                js("$('extra').click();$('attachments').replaceChildren()")
            else:
                viewport(1280,800,1)
                call('Emulation.setEmulatedMedia',features=[dict(name='prefers-reduced-motion',value='reduce')])
                assert js("getComputedStyle($('refresh')).transitionDuration==='0s'")
                call('Emulation.setEmulatedMedia',features=[])
                for event,x,buttons in [('mousePressed',200,1),('mouseMoved',270,1),('mouseReleased',270,0)]:
                    call('Input.dispatchMouseEvent',type=event,x=x,y=200,button='left',buttons=buttons,clickCount=1)
                wait("$('sidebar').offsetWidth===270")
                js("$('sideGrip').dispatchEvent(new MouseEvent('dblclick'))")
                assert js("$('sidebar').offsetWidth===200")
                assert js("""(()=>{
                  const el=row({id:'test',sender:'sender'.repeat(40)+'@example.test',subject:'',timestamp_s:0});
                  $('rows').append(el);
                  const ok=el.scrollWidth===el.clientWidth && el.querySelector('.headline').textContent==='无主题';
                  el.remove();
                  return ok;
                })()""")
                js("""applyTheme();$('listGrip').dispatchEvent(new KeyboardEvent('keydown',{key:'ArrowRight'}))""")
                assert js("document.querySelector('section').offsetWidth===320")
                viewport(720,500,1)
                visible('back')
                js("$('back').click()")
                visible('search','expand','winMin','winMax','winClose')
                js("document.activeElement.dispatchEvent(new KeyboardEvent('keydown',{key:'ArrowDown',bubbles:true}))")
                assert js("document.activeElement.dataset.mid==='4999'")
                js("document.activeElement.click()")
                wait("$('text').textContent.startsWith('正文 4999')")
                visible('back')
                mail_actions()
                viewport(1280,800,1)
                assert js("document.querySelector('section').offsetWidth===320")
                js("$('appSettings').click();$('resetLayout').click();$('appearanceDone').click();document.querySelector('.row').click()")
                wait("$('text').textContent.startsWith('<img')")
                assert js("document.querySelector('section').offsetWidth===310")
            call('Emulation.clearDeviceMetricsOverride')
            print('layout matrix passed', 'editor' if editor else 'mailbox',flush=True)
        call('Runtime.enable')
        wait('document.body?.dataset.ready')
        print('ready ms',round((time.monotonic()-start)*1000),flush=True)
        if recovery:
            assert js("!scheduleOptions('1').seen && !scheduleOptions('2').seen && scheduleOptions('3').seen")
            assert js("themePreference()==='dark' && document.documentElement.dataset.theme==='dark' && document.body.dataset.density==='compact'")
            js("document.querySelector('#drafts').click()")
            wait("document.querySelector('#entries').textContent.includes('可能已发送')")
            js("document.querySelector('#entries button').click()")
            deadline=time.monotonic()+6
            while time.monotonic()<deadline:
                pages=json.load(opener.open(f'http://127.0.0.1:{port}/json/list',timeout=1))
                found=next((p for p in pages if p['url']=='http://tauri.localhost/compose.html'),None)
                if found:break
                time.sleep(.05)
            assert found
            ws.close()
            ws=websocket.create_connection(found['webSocketDebuggerUrl'],timeout=8,suppress_origin=True)
            wait("document.body?.dataset.ready")
            assert js("document.querySelector('#send').disabled && document.querySelector('#text').disabled")
            assert js("window.__TAURI__.core.invoke('submit_editor').then(()=>false,e=>e.code==='DRAFT_CONFLICT')")
            js("document.querySelector('#close').click()")
            time.sleep(.4)
            print('interrupted send recovered as unknown and resubmission blocked',flush=True)
            return
        if empty:
            js("$('appSettings').click()")
            assert js("$('appearanceDialog').open && $('settings').disabled && $('automatic').disabled")
            wait("$('appVersion').textContent.startsWith('v')")
            if '--updates' in sys.argv:
                js("$('checkUpdate').click()")
                wait("!$('checkUpdate').disabled")
                assert js("$('updateStatus').textContent.includes('最新版本') || !$('installUpdate').hidden"), js("$('updateStatus').textContent")
                print('release channel checked',flush=True)
            js("$('appearanceDone').click()")
            js("document.querySelector('#start').click()")
            assert js("document.querySelector('dialog').open")
            for domain in ['qq.com','163.com','126.com','yeah.net']:
                js("fields.address.value='fixture@%s';fields.address.dispatchEvent(new Event('input'))" % domain)
                assert js("$('hosts').textContent")==f'收信 imap.{domain} · 993　发信 smtp.{domain} · 465'
            js("fields.address.value='fixture@163.com.test';fields.address.dispatchEvent(new Event('input'))")
            assert js("!$('manualServers').hidden && fields.imapPort.value==='993' && fields.smtpPort.value==='465'")
            js("fields.smtpSecurity.value='starttls';fields.smtpSecurity.dispatchEvent(new Event('change'))")
            assert js("fields.smtpPort.value==='587' && !form.checkValidity()")
            js("fields.address.value='fixture@gmail.com';fields.address.dispatchEvent(new Event('input'))")
            assert js("$('manualServers').hidden && fields.code.disabled && !$('add').disabled")
            js("fields.mode.value='system';fields.mode.dispatchEvent(new Event('change'))")
            assert js("!$('addSystem').hidden && $('proxyLine').hidden")
            assert js("invoke('add_provider',{address:'fixture@163.com.test',mode:'direct',code:'dummy',proxy:''}).then(()=>false,e=>e.code==='INVALID_CONFIG')")
            js("document.querySelector('#cancel').click()")
            print('empty onboarding passed')
            return
        assert js("document.querySelectorAll('.row').length")==50
        if '--groups' in sys.argv:
            wait("!$('suggest').hidden")
            assert js("$('suggest').textContent.includes('167 封')")
            if '--screenshot' in sys.argv:
                (root/'.local/round2-suggestion.png').write_bytes(base64.b64decode(call('Page.captureScreenshot')['data']))
            x,y=js("(()=>{const r=$('winMin').getBoundingClientRect();return [r.x+r.width/2,r.y+r.height/2]})()")
            call('Input.dispatchMouseEvent',type='mouseMoved',x=x,y=y)
            time.sleep(.2)
            assert js("""$('winMin').offsetWidth===36 && $('winMin').title==='最小化' &&
              getComputedStyle($('winMin'),'::before').width==='26px' &&
              getComputedStyle($('winMin'),'::before').height==='26px' &&
              getComputedStyle($('winMin'),'::before').backgroundColor!=='rgba(0, 0, 0, 0)'""")
            if '--screenshot' in sys.argv:
                (root/'.local/round2-hover.png').write_bytes(base64.b64decode(call('Page.captureScreenshot')['data']))
            call('Input.dispatchMouseEvent',type='mouseMoved',x=500,y=45)
            js("$('suggest').querySelector('button').click()")
            wait("$('rows').querySelector('.stack .badge')?.textContent==='99+'")
            assert js("rowData.get($('rows').firstChild).count===167 && $('rows').children[1].dataset.mid==='4999' && $('rows').children[2].dataset.mid==='4998'")
            js("$('accounts').querySelector('.toggle').click();$('rows').firstChild.click()")
            wait("document.querySelectorAll('.card').length===50 && !!document.querySelector('.card .snippet')")
            assert js("article.hidden && $('tools').hidden && !pendingSeen.size")
            if '--screenshot' in sys.argv:
                js("$('collection').scrollTop=0")
                time.sleep(.2)
                (root/'.local/round2-cards.png').write_bytes(base64.b64decode(call('Page.captureScreenshot')['data']))
            js("""window.calls=[];window.savedChange=changeMessage;
              changeMessage=async(target,mid,action,value)=>{calls.push([mid,action,value]);return [true,false]};
              localStorage.setItem('auto.3',JSON.stringify({minutes:0,seen:true}))""")
            time.sleep(1.1)
            assert js("!calls.length")
            js("document.querySelector('.card button').click()")
            wait("$('text').textContent.startsWith('Review')")
            js("document.activeElement.blur()")
            time.sleep(.25)
            if '--screenshot' in sys.argv:
                (root/'.local/round2-group.png').write_bytes(base64.b64decode(call('Page.captureScreenshot')['data']))
            wait("calls.length===1 && !pendingSeen.size")
            assert js("calls")==[['5000','seen',True]]
            assert js("$('rows').firstChild.classList.contains('unread') && !current.classList.contains('unread')")
            js("changeMessage=savedChange;localStorage.removeItem('auto.3')")
            js("document.querySelector('.card button').click();$('collection').lastChild.click()")
            wait("document.querySelectorAll('.card').length===100 && article.hidden")
            # The selected arrival may be outside the first page of its sender group.
            js("window.openArrival('4802')")
            wait("current?.dataset.mid==='4802' && !!current.closest('#collection') && !article.hidden")
            js("$('collection').lastChild.click()")
            wait("document.querySelectorAll('.card').length===100")
            assert js("document.querySelectorAll('#collection [data-mid=\"4802\"]').length===1")
            js("choose(null)")
            wait("!!$('rows').querySelector('.stack')")
            js("$('appSettings').click();$('groupSettings').click()")
            wait("$('groupDialog').open")
            js("$('groupItems').querySelector('button').click()")
            wait("!$('rows').querySelector('.stack') && $('rows').childElementCount===50")
            js("$('groupDialog').querySelector('.actions button').click();$('quick').querySelectorAll('button:not(.toggle)')[4].click()")
            wait("$('rows').firstChild?.dataset.mid==='5001'")
            js("$('quick').querySelectorAll('button:not(.toggle)')[1].click()")
            wait("$('rows').childElementCount===50 && $('count').textContent==='2500 封未读'")
            js("$('readAll').click()")
            wait("$('confirm').open && $('question').textContent.includes('2500')")
            js("$('no').click()")
            wait("!batchRunning")
            js("$('rows').firstChild.dispatchEvent(new MouseEvent('contextmenu',{bubbles:true}))")
            assert js("$('rowMenu').textContent.includes('标为已读') && $('rowMenu').textContent.includes('红旗')")
            js("""$('rowMenu').hidePopover();$('editQuick').click();
                $('quickItems').querySelector('input').click();
                $('quickItems').querySelectorAll('button')[1].click();
                $('quickDialog').querySelector('.actions button').click();
                $('accounts').querySelectorAll('.toggle')[1].click()""")
            assert js("""!$('all') && JSON.parse(localStorage.folderTree).order[1]==='inbox' &&
              $('accounts').querySelectorAll('[aria-expanded=true]').length===2""")
            call('Page.reload')
            time.sleep(.5)
            wait("document.body.dataset.ready && !!document.querySelector('#accounts .account')")
            assert js("""!$('all') && $('accounts').querySelectorAll('[aria-expanded=true]').length===2 &&
                !$('rows').querySelector('.stack') && $('suggest').hidden""")
            print('sender recommendations, address and account isolation, cards, pagination, cancellation and shortcuts passed',flush=True)
            return
        # Treat even a malicious cached run as text. No remote markup reaches a parser.
        with closing(sqlite3.connect(folder/'Lite-Mail-Test/Lite-Mail/mail.sqlite3')) as db,db:
            runs=[dict(text=text,bold=False,heading=heading,italic=False,code=False,quote=False)
                  for text,heading in [('安全排版',True),(attack,False)]]
            db.execute('INSERT OR REPLACE INTO body_format VALUES(5000,?)',(json.dumps(runs),))
        call('Network.enable')
        js("document.querySelector('.row').click()")
        wait("$('text').querySelector('.mail-heading')?.textContent==='安全排版'")
        time.sleep(.35)
        assert js("!window.pwned && !$('text').querySelector(':not(span)')")
        print('preview requests',events,flush=True)
        assert not any('127.0.0.1:1/' in url or url.startswith('file:') for url in events)
        assert events==['http://ipc.localhost/body','http://ipc.localhost/change_message']
        events.clear()
        before_files=set((folder/'Lite-Mail-Test/Lite-Mail').rglob('*'))
        js("$('formatBody').click()")
        assert js("bodyMode()==='formatted' && !$('text').childElementCount")
        js("$('formatBody').click()")
        wait("$('text').querySelector('.mail-heading')?.textContent==='安全排版'")
        time.sleep(.4)
        assert js("!window.pwned && $('text').querySelectorAll('*').length===2 && !$('text').querySelector(':not(span)') && $('text').textContent.includes('<script>')")
        assert not events, events
        assert not (set((folder/'Lite-Mail-Test/Lite-Mail').rglob('*'))-before_files)
        js("$('appSettings').click();document.querySelector('input[value=plain]').click();$('appearanceDone').click()")
        assert js("localStorage.bodyMode==='plain'")
        assert js("$('text').childElementCount===0 && $('text').textContent.startsWith('<img')")
        print('inert formatted reading passed',flush=True)
        height=js("current.offsetHeight")
        js("""$('appSettings').click();
              document.querySelector('input[value=dark]').click();
              document.querySelector('input[value=compact]').click()""")
        assert js("document.documentElement.dataset.theme==='dark' && current.dataset.mid==='5000'")
        assert js("current.offsetHeight")<height
        js("document.querySelector('input[value=relaxed]').click()")
        assert js("current.offsetHeight")>height
        js("$('resetLayout').click()")
        assert js("current.offsetHeight")==height
        assert js("themePreference()==='dark' && $('text').textContent.startsWith('<img')")
        js("""(()=>{
          const save=Storage.prototype.setItem;
          try{
            Storage.prototype.setItem=()=>{throw new Error('storage unavailable')};
            document.querySelector('input[value=light]').click();
            document.querySelector('input[value=compact]').click();
          }finally{Storage.prototype.setItem=save}
        })()""")
        assert js("""$('appearanceStatus').textContent.includes('无法保存') &&
          document.querySelector('input[value=dark]').checked && document.documentElement.dataset.theme==='dark' &&
          document.querySelector('input[value=standard]').checked && document.body.dataset.density==='standard'""")
        js("document.querySelector('input[value=system]').click();$('appearanceDone').click()")
        assert not events,events
        js("$('reloadBody').click()")
        wait("$('reloadBody').textContent==='重试获取排版'")
        assert js("$('text').textContent.startsWith('<img') && $('actionError').textContent.includes('已保留原正文')")
        events.clear()
        print('appearance, density, reset and reading preservation passed',flush=True)
        wait("document.querySelectorAll('.snippet').length===49")
        js("$('snippets').click()")
        assert js("!document.querySelector('.snippet') && $('snippets').getAttribute('aria-pressed')==='false'")
        events.clear()
        js("$('snippets').click()")
        wait("document.querySelectorAll('.snippet').length===49")
        assert js("""current.querySelector('.snippet').textContent.startsWith('<img') &&
            !$('rows').querySelector('img,script,iframe,form,style') && !window.pwned &&
            !document.querySelector('[data-mid="4951"] .snippet') &&
            current.querySelector('.info').title==='team3@example.test'""")
        assert events==['http://ipc.localhost/cached_snippets'],events
        js("$('snippets').click()")
        assert js("!document.querySelector('.snippet') && current.dataset.mid==='5000'")
        with closing(sqlite3.connect(folder/'Lite-Mail-Test/Lite-Mail/mail.sqlite3')) as db,db:
            db.execute("INSERT INTO inspected VALUES(5001)")
            db.executemany("INSERT INTO attachments VALUES(5001,?,?,'text/plain',1024)",
                           [(i,f'附件_{i}%.txt') for i in range(1,54)])
        events.clear()
        js("$('fileCenter').click()")
        wait("$('fileList').childElementCount===50 && !$('fileNext').hidden")
        js("$('fileNext').click()")
        wait("$('fileList').childElementCount===53 && $('fileNext').hidden")
        js("$('fileSearch').value='附件_1%';$('fileSearch').dispatchEvent(new InputEvent('input'))")
        wait("$('fileList').childElementCount===1")
        assert js("$('fileList').textContent.includes('已发送') && $('fileList').textContent.includes('附件_1%.txt')")
        assert events==['http://ipc.localhost/known_files']*3,events
        js("$('fileDone').click()")
        wait("!$('fileList').childElementCount")
        print('attachment index pagination, local search and no automatic download passed',flush=True)
        if '--layout' in sys.argv:
            layout_check()
        assert js("window.__TAURI__.core.invoke('plugin:window|destroy').then(()=>false,()=>true)")
        assert js("window.__TAURI__.core.invoke('submit_draft').then(()=>false,()=>true)")
        js("document.querySelector('#more').click()")
        wait("document.querySelectorAll('.row').length===100")
        assert js("new Set([...document.querySelectorAll('.row')].map(e=>e.dataset.mid)).size")==100
        assert js("[...document.querySelectorAll('.row')].every((x,i)=>Number(x.dataset.mid)===5000-i)")
        events.clear()
        js("$('snippets').click()")
        wait("document.querySelectorAll('.snippet').length===99")
        assert events==['http://ipc.localhost/cached_snippets']*2,events
        js("$('snippets').click()")
        print('cached snippets, safe text, paging and no automatic download passed',flush=True)
        events.clear()
        js("""$('selectMode').click();$('pickPage').click();$('rows').lastElementChild.click()""")
        assert js("pickedRows().length===50 && !$('applyBatch').disabled && !current")
        js("""$('scroll').scrollTop=$('rows').firstChild.offsetHeight*12;
              $('appSettings').click();document.querySelector('input[value=compact]').click()""")
        assert js("pickedRows().length===50 && Math.abs($('scroll').scrollTop/$('rows').firstChild.offsetHeight-12)<0.1")
        js("document.querySelector('input[value=standard]').click();$('appearanceDone').click();$('scroll').scrollTop=0")
        js("$('clearPicks').click()")
        assert js("!pickedRows().length && $('applyBatch').disabled")
        js("""$('rows').children[0].click();$('rows').children[1].click();
              $('batchAction').value='unstarred';$('applyBatch').click()""")
        assert js("$('question').textContent.includes('取消红旗') && $('warning').textContent.includes('team3@') && $('warning').textContent.includes('team2@')")
        js("$('no').click()")
        wait("!batchRunning")
        assert not events,events
        # Both synthetic accounts lack credentials. Keep unconfirmed rows selected.
        js("$('applyBatch').click();$('yes').click()")
        wait("!batchRunning")
        assert events.count('http://ipc.localhost/batch_flags')==2,events
        assert js("pickedRows().length===2 && $('notice').textContent.includes('2 封未确认')")
        assert js("invoke('batch_flags',{...versioned('3'),messages:['5000','5000'],action:'seen',value:true}).then(()=>false,e=>e.code==='INVALID_CONFIG')")
        js("$('selectMode').click()")
        assert js("!selecting && !pickedRows().length")
        print('batch limit, cancellation, account grouping and failure retention passed',flush=True)
        # Hold one IPC response to prove that a late A cannot overwrite a newer B.
        js("""window.originalFetch=window.fetch;window.held=false;
            window.fetch=async(...args)=>{
              const req=window.originalFetch(...args);
              if(!window.held && String(args[0]).endsWith('/body')){
                window.held=true;
                await new Promise(resolve=>window.releaseFirst=resolve);
              }
              return req;
            };
            $('appSettings').click();document.querySelector('input[value=light]').click();$('appearanceDone').click();
            document.querySelectorAll('.row')[2].click();
            document.querySelectorAll('.row')[1].click()""")
        wait("document.querySelector('#text').textContent.startsWith('正文 4999')")
        assert js("window.held")
        js("window.releaseFirst();window.fetch=window.originalFetch;0")
        time.sleep(.15)
        assert js("document.querySelector('#text').textContent.startsWith('正文 4999')")
        if '--screenshot' in sys.argv:
            (root/'.local').mkdir(exist_ok=True)
            (root/'.local/desktop.png').write_bytes(base64.b64decode(call('Page.captureScreenshot')['data']))
        js("document.querySelector('#accounts .account').click()")
        wait("document.querySelector('#coverage').textContent.includes('1666')")
        wait("$('folders').options.length===2")
        assert js("$('folders').options[1].text.startsWith('已发送')")
        js("$('folders').selectedIndex=1;$('folders').dispatchEvent(new Event('change'))")
        wait("$('rows').childElementCount===1 && $('rows').firstChild.dataset.mid==='5001' && !$('older').hidden")
        js("$('older').click()")
        wait("!busy && $('notice').textContent.length>0")
        assert js("$('rows').firstChild.dataset.mid==='5001'")
        js("$('folders').selectedIndex=0;$('folders').dispatchEvent(new Event('change'))")
        wait("$('rows').childElementCount===50")
        js("""$('search').value='正文 4998';
          $('search').dispatchEvent(new InputEvent('input',{bubbles:true}))""")
        wait("document.querySelectorAll('.row').length===1 && document.querySelector('.row').dataset.mid==='4998'")
        js("""$('selectMode').click();$('pickPage').click();
              $('rows').firstElementChild.dispatchEvent(new KeyboardEvent('keydown',{key:'Escape',bubbles:true}))""")
        assert js("!selecting && $('search').value==='正文 4998' && $('rows').childElementCount===1")
        js("document.querySelector('#all').click()")
        wait("document.querySelectorAll('.row').length===50")
        js("document.querySelector('[data-filter=unread]').click()")
        wait("document.querySelectorAll('.row.unread').length===50")
        js("$('more').click()")
        wait("document.querySelectorAll('.row.unread').length===100")
        assert js("new Set([...document.querySelectorAll('.row')].map(x=>x.dataset.mid)).size===100")
        js("document.querySelector('[data-filter=starred]').click()")
        wait("document.querySelectorAll('.row').length===50")
        assert js("[...document.querySelectorAll('.row')].every(x=>Number(x.dataset.mid)%7===0)")
        js("$('search').value='正文 4999';$('search').dispatchEvent(new InputEvent('input'))")
        wait("$('hint').textContent==='未找到匹配邮件'")
        js("$('all').click()")
        wait("document.querySelectorAll('.row').length===50")
        assert js("document.querySelector('[data-filter=all]').getAttribute('aria-pressed')==='true'")
        assert js("document.querySelectorAll('#accounts .sync').length===3")
        assert js("invoke('schedule',{account:'1',minutes:1,startup:false,notify:false}).then(()=>false,e=>e.code==='INVALID_CONFIG')")
        js("$('appSettings').click();$('automatic').click();$('interval').value='15';$('attention').click();$('autoSave').click()")
        wait("!$('schedule').open && scheduleOptions('1').minutes===15")
        assert js("scheduleOptions('1').notify && !scheduleOptions('2').minutes")
        js("$('appSettings').click();$('automatic').click();$('interval').value='0';$('attention').click();$('autoSave').click()")
        wait("!$('schedule').open && !scheduleOptions('1').minutes")
        js("invoke('schedule',{account:'2',minutes:0,startup:true,notify:false})")
        wait("syncErrors.has('2')")
        js("document.querySelector('[data-mid=\"4999\"]').click()")
        wait("$('text').textContent.startsWith('正文 4999')")
        js("window.mailUpdate('2',1,'OK')")
        assert js("!$('arrivals').hidden && $('text').textContent.startsWith('正文 4999')")
        js("$('arrivals').click()")
        wait("account==='2' && $('rows').childElementCount===50")
        js("$('all').click()")
        wait("$('rows').childElementCount===50")
        print('per-account timer, startup error, alert and preview preservation passed',flush=True)
        assert js("accounts.every(a=>scheduleOptions(a.account_id).seen)")
        events.clear()
        js("""localStorage.setItem('auto.2',JSON.stringify({minutes:0}));
            $('appSettings').click();$('automatic').click();$('autoAccount').value='2';selectSchedule()""")
        assert js("$('autoSeen').checked")
        js("$('autoSeen').click();$('autoSave').click()")
        wait("!$('schedule').open && !scheduleOptions('2').seen")
        js("$('appSettings').click();$('automatic').click();$('autoAccount').value='2';selectSchedule()")
        assert js("!$('autoSeen').checked && scheduleOptions('1').seen")
        js("$('autoCancel').click()")
        assert js("!scheduleOptions('2').seen && !scheduleOptions('1').minutes")
        assert not events,events
        js("""(async()=>{
          const el=document.querySelector('[data-mid="4998"]'), original=fetchBody;
          fetchBody=async()=>{throw {message:'read failed',retryable:true}};
          try{await openBody(rowData.get(el),el,true)}finally{fetchBody=original}
        })()""")
        assert js("$('text').textContent==='read failed'")
        time.sleep(1.15)
        js("0")
        assert not events,events
        js("""document.querySelector('[data-mid="4998"]').click()""")
        wait("$('text').textContent.startsWith('正文 4998')")
        assert js("current.matches('.unread[data-reading]') && getComputedStyle(current.querySelector('.sender'),'::before').content==='none'")
        js("""document.querySelector('[data-mid="4996"]').click()""")
        wait("$('text').textContent.startsWith('正文 4996')")
        time.sleep(1.15)
        js("0")
        assert not any(url.endswith('/change_message') for url in events),events
        assert js("""document.querySelector('[data-mid="4998"]').matches('.unread:not([data-reading])')""")
        # The synthetic account has no usable credentials. A failed write keeps the row unread.
        js("""document.querySelector('[data-mid="4998"]').click()""")
        wait("$('actionError').textContent.includes('自动标记已读失败')")
        assert events.count('http://ipc.localhost/change_message')==1,events
        assert js("current.classList.contains('unread') && !current.hasAttribute('data-reading') && !$('seen').disabled")
        # Simulate the server-confirmed result to check the unread filter and retained body.
        js("""window.originalChange=changeMessage;window.seenCalls=[];
          changeMessage=async(target,mid,action,value)=>{
            seenCalls.push([target.account,mid,action,value]);return [true,false]
          };
          document.querySelector('[data-filter=unread]').click()""")
        wait("$('rows').childElementCount===50")
        js("""document.querySelector('[data-mid="4998"]').click()""")
        wait("$('seen').textContent==='标为未读' && !pendingSeen.size")
        assert js("seenCalls")==[['1','4998','seen',True]]
        assert js("current.isConnected && !current.classList.contains('unread') && $('text').textContent.startsWith('正文 4998')")
        js("""document.querySelector('[data-mid="4996"]').click()""")
        assert js("""!document.querySelector('[data-mid="4998"]')""")
        js("changeMessage=window.originalChange;$('appSettings').click();$('automatic').click();$('autoSeen').click();$('autoSave').click()")
        wait("!$('schedule').open && !scheduleOptions('1').seen")
        js("$('all').click()")
        wait("$('rows').childElementCount===50")
        print('default read marking, opt-out, rapid switch, account isolation, failed write and unread view passed',flush=True)
        js("sync([accounts[0].account_id]);0")
        wait("!busy && document.querySelectorAll('#accounts .failed').length===1")
        assert js("document.querySelectorAll('.row').length===50")
        print('filtered paging, search and account status passed',flush=True)
        # A local read of an uncached message does not trigger a connection.
        assert js("window.__TAURI__.core.invoke('body',{message:'1',download:false}).then(()=>false,e=>e.code==='NOT_CACHED')")
        # Real cache miss, simulated offline first download and successful retry.
        js("""window.originalBody=fetchBody;window.downloads=[];
          fetchBody=async id=>{
            downloads.push(id);
            if(downloads.length===1)throw {code:'OFFLINE',retryable:true,message:'offline'};
            return {text:'retried',files:[]};
          };
          document.querySelector('[data-mid="4951"]').click()""")
        wait("document.querySelector('#text').textContent==='正在下载正文…'")
        js("document.querySelector('[data-mid=\"4999\"]').click()")
        time.sleep(.25)
        assert js("downloads.length===0 && document.querySelector('#text').textContent.startsWith('正文 4999')")
        js("document.querySelector('[data-mid=\"4951\"]').click()")
        wait("document.querySelector('#text').textContent==='offline' && !document.querySelector('#download').hidden")
        js("document.querySelector('#download').click()")
        wait("document.querySelector('#text').textContent==='retried'")
        assert js("downloads.join(',')==='4951,4951'")
        js("fetchBody=window.originalBody;0")
        print('cache miss, rapid switch, automatic download and retry passed',flush=True)
        with closing(sqlite3.connect(folder/'Lite-Mail-Test/Lite-Mail/mail.sqlite3')) as db:
            assert db.execute('select seen from messages where id=5000').fetchone()==(0,)
        print('permissions, paging, scope, search, theme, late response, read-only body passed',flush=True)
        times=js("""(async()=>{
          const times=[];
          for(let i=0;i<30;i++){
            const start=performance.now();
            document.querySelectorAll('.row')[i%2+1].click();
            const expected='正文 '+(4999-i%2);
            while(!document.querySelector('#text').textContent.startsWith(expected)){
              if(performance.now()-start>2000)throw Error('preview timeout');
              await new Promise(resolve=>setTimeout(resolve,1));
            }
            times.push(performance.now()-start);
          }
          return times.sort((a,b)=>a-b);
        })()""")
        print('cached body DOM median / p95 ms',round((times[14]+times[15])/2,2),round(times[28],2))
        if '--operations' in sys.argv:
            main_socket=ws
            def editor_socket():
                deadline=time.monotonic()+6
                while time.monotonic()<deadline:
                    pages=json.load(opener.open(f'http://127.0.0.1:{port}/json/list',timeout=1))
                    for page in pages:
                        if page['url']=='http://tauri.localhost/compose.html':
                            return websocket.create_connection(page['webSocketDebuggerUrl'],timeout=8,suppress_origin=True)
                    time.sleep(.05)
                raise RuntimeError(js("document.querySelector('#notice').textContent"))
            assert js("window.__TAURI__.core.invoke('submit_editor').then(()=>false,()=>true)")
            js("$('appSettings').click();$('settings').click()")
            js("""document.querySelector('#mode').value='http_connect';
                document.querySelector('#mode').dispatchEvent(new Event('change'));
                document.querySelector('#proxy').value='127.0.0.1:1';
                document.querySelector('#probe').click()""")
            wait("document.querySelector('#probeResult').textContent.includes('无法连接代理')")
            assert js("window.__TAURI__.core.invoke('inboxes').then(a=>a[0].route==='direct')")
            js("document.querySelector('#apply').click()")
            wait("!document.querySelector('#config').open")
            assert js("window.__TAURI__.core.invoke('inboxes').then(a=>a[0].version==='2'&&a[0].route==='http_connect')")
            js("""$('appSettings').click();$('settings').click();
                document.querySelector('#probe').click();
                document.querySelector('#which').selectedIndex=1;
                document.querySelector('#which').dispatchEvent(new Event('change'))""")
            time.sleep(2.5)
            assert js("document.querySelector('#probeResult').textContent.includes('未测试')")
            js("document.querySelector('#dismiss').click()")
            js("document.querySelector('#seen').click()")
            wait("document.querySelector('#actionError').textContent.length>0")
            assert js("document.querySelector('.row[aria-current=true]').classList.contains('unread')===true")
            js("document.querySelector('#starred').click()")
            wait("document.querySelector('#actionError').textContent.length>0")
            assert js("$('starred').title==='取消红旗' && $('starred').getAttribute('aria-pressed')==='true' && current.matches('.flagged')")
            events.clear()
            js("$('archive').click()")
            assert js("$('question').textContent.includes('归档') && $('warning').textContent.includes('@example.test')")
            # close() hides the dialog synchronously, but ask() resolves on the later close event.
            def answer_move(button):
                js("""new Promise(resolve=>{
                  $('confirm').addEventListener('close',()=>resolve(true),{once:true});
                  $('%s').click();
                })""" % button)
            answer_move('no')
            assert not any(url.endswith('/change_message') for url in events)
            before=js("current.dataset.mid")
            js("$('archive').click()")
            answer_move('yes')
            wait("!$('archive').disabled && $('actionError').textContent.length>0 && !$('confirm').open")
            assert events.count('http://ipc.localhost/change_message')==1,events
            assert js("current.dataset.mid")==before and js("$('rows').childElementCount===50")
            js("$('trash').click()")
            answer_move('yes')
            wait("document.querySelector('#actionError').textContent.length>0")
            assert js("document.querySelectorAll('.row').length===50")
            js("$('trash').click()")
            answer_move('no')
            assert js("document.querySelectorAll('.row').length===50")
            js("document.querySelector('#write').click();document.querySelector('#senders button').click()")
            ws=editor_socket()
            wait("document.body?.dataset.ready")
            assert js("document.querySelector('#from').textContent==='team1@example.test'")
            if '--layout' in sys.argv:
                layout_check(editor=True)
            if '--screenshot' in sys.argv:
                (root/'.local/editor.png').write_bytes(base64.b64decode(call('Page.captureScreenshot')['data']))
            assert js("window.__TAURI__.core.invoke('inboxes').then(()=>false,()=>true)")
            assert js("window.__TAURI__.core.invoke('known_files',{term:''}).then(()=>false,()=>true)")
            assert js("window.__TAURI__.core.invoke('cached_snippets',{folder:'INBOX',messages:['5000']}).then(()=>false,()=>true)")
            assert js("window.__TAURI__.core.invoke('clear_cached_bodies',{account:'1',version:'1'}).then(()=>false,()=>true)")
            js("""document.querySelector('#to').value='local@example.test';
                document.querySelector('#subject').value='离线测试';
                document.querySelector('#text').value='仅用于本机测试';
                document.querySelector('#text').dispatchEvent(new InputEvent('input'))""")
            wait("document.querySelector('#status').textContent.startsWith('已保存')")
            editor_ws=ws
            ws=main_socket
            js("""$('appSettings').click();document.querySelector('input[value=dark]').click();
                  document.querySelector('input[value=compact]').click();$('appearanceDone').click()""")
            ws=editor_ws
            wait("document.documentElement.dataset.theme==='dark'")
            assert js("$('text').value==='仅用于本机测试' && $('subject').value==='离线测试'")
            js("""document.querySelector('#switch').selectedIndex=1;
                document.querySelector('#switch').dispatchEvent(new Event('change'))""")
            wait("document.querySelector('#decision').open")
            js("document.querySelector('#yes').click()")
            wait("document.querySelector('#from').textContent==='team2@example.test'")
            assert js("document.querySelector('#text').value==='仅用于本机测试'")
            js("""document.dispatchEvent(new KeyboardEvent('keydown',{key:'Enter',ctrlKey:true,isComposing:true}))""")
            assert not js("document.querySelector('#decision').open")
            assert js("!tooLarge('中文😀',10) && tooLarge('中文😀',9)")
            call('Network.enable')
            events.clear()
            js("""document.querySelector('#text').value='a'.repeat(2097153);
                document.querySelector('#text').dispatchEvent(new InputEvent('input'));
                document.querySelector('#close').click()""")
            wait("document.querySelector('#status').textContent.includes('重试')")
            assert not any(url.endswith('/save_editor') for url in events)
            js("""document.querySelector('#text').value='关闭前修改';
                document.querySelector('#text').dispatchEvent(new InputEvent('input'));
                document.querySelector('#close').click()""")
            ws.close()
            ws=main_socket
            time.sleep(.5)
            js("document.querySelector('#drafts').click()")
            wait("document.querySelector('#entries').textContent.includes('离线测试')")
            js("document.querySelector('#entries button').click()")
            ws=editor_socket()
            wait("document.body?.dataset.ready")
            assert js("document.querySelector('#text').value==='关闭前修改'")
            call('Network.enable')
            events.clear()
            js("document.querySelector('#send').click();document.querySelector('#send').click()")
            wait("document.querySelector('#decision').open")
            js("document.querySelector('#yes').click()")
            wait("document.querySelector('#status').classList.contains('error')")
            assert events.count('http://ipc.localhost/submit_editor')==1,events
            js("document.querySelector('#discard').click();document.querySelector('#yes').click()")
            ws.close()
            ws=main_socket
            time.sleep(.5)
            assert js("window.__TAURI__.core.invoke('drafts',{account:'1'}).then(items=>items.length===0)")
            assert js("window.__TAURI__.core.invoke('drafts',{account:'2'}).then(items=>items.length===0)")
            print('proxy isolation, failed edit, cross-window ACL, IME, autosave, failed close and discard passed',flush=True)
        if '--post-read' in sys.argv:
            from memory import sample, window, user
            ws.close()
            hwnd = window(proc.pid)
            assert hwnd
            time.sleep(12)
            sample(app, 'after 30 reads, visible 12s')
            user.ShowWindowAsync(hwnd, 6)
            time.sleep(10)
            assert user.IsIconic(hwnd)
            sample(app, 'after 30 reads, minimized 10s')
            time.sleep(50)
            assert user.IsIconic(hwnd)
            sample(app, 'after 30 reads, minimized 60s')
            resumed = time.monotonic()
            user.ShowWindowAsync(hwnd, 9)
            ws = websocket.create_connection(target['webSocketDebuggerUrl'],timeout=8,suppress_origin=True)
            wait("document.visibilityState==='visible'")
            assert js("document.querySelector('#text').textContent.startsWith('正文 4998')")
            js("document.querySelectorAll('.row')[1].click()")
            wait("document.querySelector('#text').textContent.startsWith('正文 4999')")
            print('restore + reattach + next read ms',round((time.monotonic()-resumed)*1000),flush=True)
            return
        if '--cycles' in sys.argv:
            from memory import sample, window, user
            hwnd = window(proc.pid)
            assert hwnd
            js("document.querySelector('#add').click();document.querySelector('[name=address]').value='fixture@example.test'")
            time.sleep(3)
            sample(app, 'after 30 reads')
            for n, delay in enumerate([10, .15, .15, 1, .2]):
                user.ShowWindowAsync(hwnd, 6)
                time.sleep(delay)
                assert user.IsIconic(hwnd)
                if n == 0:
                    sample(app, 'minimized 10s after reads')
                user.ShowWindowAsync(hwnd, 9)
                time.sleep(.25)
                assert not user.IsIconic(hwnd)
                wait("document.visibilityState==='visible'")
                assert js("document.querySelector('dialog').open && document.querySelector('[name=address]').value==='fixture@example.test'")
                assert js("document.querySelector('#text').textContent.startsWith('正文 4998')")
            js("document.querySelector('#cancel').click();document.querySelector('.row').click()")
            wait("document.querySelector('#text').textContent.startsWith('<img')")
            print('restore × 5 and subsequent IPC passed',flush=True)
        if '--operations' in sys.argv:
            js("$('all').click()")
            wait("$('rows').childElementCount===50")
            js("$('rows').firstElementChild.click()")
            wait("$('text').textContent.startsWith('<img') && !readingBodies.size")
            js("$('snippets').click()")
            wait("current.querySelector('.snippet')!==null")
            events.clear()
            js("""$('appSettings').click();$('settings').click();$('which').value='3';$('which').dispatchEvent(new Event('change'));
                  $('clearBodies').click()""")
            assert js("$('warning').textContent.includes('team3@example.test')")
            js("$('no').click()")
            wait("!$('confirm').open")
            assert not events,events
            js("$('clearBodies').click();$('yes').click()")
            wait("$('cacheStatus').textContent.includes('已清理') && !$('clearBodies').disabled")
            assert js("!$('text').textContent && !current && $('rows').childElementCount===50")
            wait("document.querySelector('[data-mid=\"4999\"] .snippet')!==null")
            assert js("!document.querySelector('[data-mid=\"5000\"] .snippet')")
            assert events.count('http://ipc.localhost/clear_cached_bodies')==1,events
            assert not any(url.endswith(('/refresh','/body')) for url in events)
            with closing(sqlite3.connect(folder/'Lite-Mail-Test/Lite-Mail/mail.sqlite3')) as db:
                assert db.execute('SELECT count(*) FROM bodies JOIN messages ON message=id WHERE account=3').fetchone()==(0,)
                assert db.execute('SELECT count(*) FROM bodies WHERE message=4999').fetchone()==(1,)
            js("$('dismiss').click();$('snippets').click()")
            print('local body cleanup, cancellation and account isolation passed',flush=True)
        if '--idle' in sys.argv:
            js('0')
            events.clear()
            processes=[app]+app.children(recursive=True)
            for p in processes:p.cpu_percent()
            duration=max(1,min(86400,int(os.environ.get('LITE_MAIL_IDLE_SECONDS','300'))))
            deadline=time.monotonic()+duration
            while time.monotonic()<deadline:
                time.sleep(max(0,min(60,deadline-time.monotonic())))
                if proc.poll() is not None:
                    raise RuntimeError(f'unexpected exit {proc.returncode}')
                live=[app]+app.children(recursive=True)
                print('idle elapsed s',round(duration+time.monotonic()-deadline),'processes',len(live),
                      'rss bytes',sum(p.memory_info().rss for p in live if p.is_running()),flush=True)
            js('0')
            active=[p for p in processes if p.is_running()]
            print('idle processes',len(active),'rss bytes',sum(p.memory_info().rss for p in active),
                  'cpu %',sum(p.cpu_percent() for p in active),'requests',events,flush=True)
    finally:
        if 'ws' in locals():ws.close()
        exit_from_tray(proc)
        try:proc.wait(8)
        except subprocess.TimeoutExpired:
            proc.kill()
            raise
        time.sleep(.5)

if __name__=='__main__':
    with tempfile.TemporaryDirectory(ignore_cleanup_errors=True) as temp:
        run(Path(temp)/'seeded')
        if '--operations' in sys.argv:
            with closing(sqlite3.connect(Path(temp)/'seeded/Lite-Mail-Test/Lite-Mail/mail.sqlite3')) as db,db:
                # Seed legacy payloads for the transactional protection upgrade.
                db.execute("PRAGMA user_version=13")
                content=json.dumps(dict(to=['local@example.test'],cc=[],bcc=[],subject='held',text='held body'))
                mid=db.execute("INSERT INTO drafts(account,revision,content) VALUES(1,1,?)",(content,)).lastrowid
                db.execute("""INSERT INTO outbox(operation,account,draft,revision,sender,message_id,wire,recipients,state)
                    VALUES('interrupted',1,?,1,'team1@example.test','<one@example.test>',X'01','[]','sending')""",(mid,))
            run(Path(temp)/'seeded',recovery=True)
        run(Path(temp)/'empty',True)
