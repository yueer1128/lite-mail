"use strict";
const $ = id => document.getElementById(id);
const invoke = window.__TAURI__.core.invoke;
const dialog = document.querySelector("dialog"), form = document.querySelector("form");
const article = document.querySelector("article");
let accounts = [], account = null, current = null, next = null;
let generation = 0, reading = 0, timer, busy = false;
let filter="all";
let selecting=false,batchRunning=false;
const rowData=new WeakMap();
let folder="INBOX",folderSeq=0,folderInfo=[],historyDone=false;
// Decode IMAP modified UTF-7 for display only. Keep the server name as the key.
function folderLabel(name){
  if(name==="INBOX")return "收件箱";
  return name.replace(/&([A-Za-z0-9+,]*)-/g,(raw,code)=>{
    if(!code)return "&";
    try{
      const bytes=Uint8Array.from(atob(code.replaceAll(",","/")),c=>c.charCodeAt(0));
      const label=new TextDecoder("utf-16be",{fatal:true}).decode(bytes);
      return /[\x00-\x1f\x7f]/.test(label)?raw:label;
    }catch{return raw}
  });
}
async function loadFolders(){
  const seq=++folderSeq;
  $("folders").hidden=!account;
  $("folderBar").hidden=!account;
  if(!account)return;
  try{
    const data=await invoke("folders",{account});
    if(seq!==folderSeq)return;
    folderInfo=data;
    if(!data.some(f=>f.name==="INBOX"))data.unshift({name:"INBOX",unread:null});
    $("folders").replaceChildren(...data.map(f=>new Option(folderLabel(f.name)+
      (f.unread===null?" · 未同步":" · 本地 "+f.cached+" 封，未读 "+f.unread),f.name)));
    $("folders").value=folder;
  }catch(e){if(seq===folderSeq)$("notice").textContent=why(e)}
}
const syncing=new Set(),syncErrors=new Map();
const address = id => accounts.find(a => a.account_id === id)?.address || "";
const fmt = seconds => new Date(seconds * 1000).toLocaleString("zh-CN",{dateStyle:"short",timeStyle:"short"});
const why = error => error?.message || "操作未完成，请重试。";
function node(tag, cls, text) {
  const el = document.createElement(tag);
  el.className = cls;
  el.textContent = text;
  return el;
}
function showEmpty(title, guide){
  closeCollection();
  current=null;
  $("tools").hidden=true;
  reading++;
  document.body.classList.remove("reading");
  article.hidden=true;
  $("empty").hidden=false;
  renderBodyMode=null;
  $("reloadBody").hidden=true;
  $("reloadBody").onclick=null;
  $("formatBody").onclick=null;
  $("text").textContent="";
  $("hint").textContent=title;
  $("guide").textContent=guide;
  $("start").hidden=accounts.length!==0;
}
function renderAccounts(){
  drawTree();
  if(directorySource!==accounts)refreshDirectory();
  $("refresh").disabled=busy||!accounts.length;
  $("selectMode").disabled=busy;
  if(selecting)$("applyBatch").disabled=busy||!pickedRows().length;
  $("search").disabled=!accounts.length;
  $("filters").hidden=!accounts.length;
  for(const key of ["settings","write","drafts","automatic","fileCenter"])$(key).disabled=!accounts.length;
}
function setFilter(value){
  filter=value;
  $("filterMenu").classList.toggle("active",value!=="all");
  for(const button of $("filters").children)button.setAttribute("aria-pressed",String(button.dataset.filter===value));
}
for(const button of $("filters").children)button.onclick=()=>{
  if(filter===button.dataset.filter)return;
  clearTimeout(timer);
  setFilter(button.dataset.filter);
  list();
};
function choose(id,name="INBOX",kind="physical"){
  view=kind;
  clearTimeout(timer);
  if(account!==id){folderInfo=[];$("folders").replaceChildren()}
  account=id;
  folder=name;
  historyDone=false;
  setFilter("all");
  $("search").value="";
  $("notice").textContent="";
  renderAccounts();
  loadFolders();
  return list();
}
window.openArrival=async message=>{
  try{
    const m=await invoke("inbox_item",{message});
    if(!info(m.account_id))accounts=await invoke("inboxes");
    if(!await choose(m.account_id))return;
    const rows=[...$("rows").children];
    const stack=rows.find(x=>{
      const data=rowData.get(x);
      return data.count>1&&data.address&&data.address===m.address;
    });
    if(stack){
      stack.scrollIntoView({block:"nearest"});
      return openCollection(rowData.get(stack),stack,m);
    }
    // A delayed message with an old Date header may fall outside page one.
    let el=rows.find(x=>x.dataset.mid===message);
    if(!el){el=row(m);$("rows").prepend(el)}
    el.scrollIntoView({block:"nearest"});
    await openBody(rowData.get(el),el);
  }catch(e){$("notice").textContent=why(e)}
};
$("folders").onchange=()=>choose(account,$("folders").value);
let snippetsEnabled=false,snippetEpoch=0;
try{snippetsEnabled=localStorage.getItem("showSnippets")!=="false"}catch{}
$("snippets").setAttribute("aria-pressed",String(snippetsEnabled));
function renderInfo(el,m){
  const info=el.querySelector(".info");
  const status=address(m.account_id);
  info.replaceChildren();
  if(snippetsEnabled&&m.snippet){
    info.append(node("span","snippet crop",m.snippet));
  }else info.textContent=status;
  info.title=status;
}
async function loadSnippets(rows){
  if(!snippetsEnabled)return;
  const epoch=snippetEpoch;
  const sets=Object.groupBy(rows.filter(el=>rowData.get(el).cached),el=>{
    const m=rowData.get(el);
    return m.folder==="INBOX"?"inbox":JSON.stringify([m.account_id,m.folder]);
  });
  for(const cached of Object.values(sets)){
    const first=rowData.get(cached[0]);
    const scope={folder:first.folder,account:first.folder==="INBOX"?null:first.account_id};
    for(let i=0;i<cached.length;i+=50){
      const page=cached.slice(i,i+50);
      if(epoch!==snippetEpoch||!page.some(el=>el.isConnected))return;
      try{
        const result=await invoke("cached_snippets",{...scope,messages:page.map(el=>el.dataset.mid)});
        if(epoch!==snippetEpoch)return;
        const lines=new Map(result);
        for(const el of page){
          if(!el.isConnected)continue;
          const m=rowData.get(el);
          m.snippet=lines.get(m.id);
          renderInfo(el,m);
        }
      }catch(e){
        if(epoch===snippetEpoch)$("notice").textContent="无法读取本地摘要。"+why(e);
        return;
      }
    }
  }
}
$("snippets").onclick=()=>{
  try{localStorage.setItem("showSnippets",String(!snippetsEnabled))}
  catch{$("notice").textContent="无法保存摘要设置。";return}
  snippetsEnabled=!snippetsEnabled;
  snippetEpoch++;
  $("snippets").setAttribute("aria-pressed",String(snippetsEnabled));
  const rows=[...$("rows").children,...$("collection").querySelectorAll(".summary")];
  if(snippetsEnabled)loadSnippets(rows);
  else for(const el of rows){
    const m=rowData.get(el);
    delete m.snippet;
    renderInfo(el,m);
  }
};
function shortDate(seconds){
  const d=new Date(seconds*1000);
  return d.toDateString()===new Date().toDateString()?d.toTimeString().slice(0,5):(d.getMonth()+1)+"/"+d.getDate();
}
function row(m){
  const sender=senderName(m);
  const el=node("button","row"+(m.seen?"":" unread"),"");
  el.dataset.mid=m.id;
  const color=Array.from(sender).reduce((a,c)=>(a*31+c.codePointAt(0))%5,0);
  el.append(node("span","avatar c"+color,Array.from(sender)[0].toUpperCase()),
    node("span","sender crop",(m.category?"【"+m.category+"】":"")+sender),node("span","date",shortDate(m.timestamp_s)),
    node("span","headline crop",m.subject||"无主题"),
    node("span","info crop",""));
  el.classList.toggle("flagged",!!m.starred);
  el.querySelector(".sender").title=m.sender;
  renderInfo(el,m);
  rowData.set(el,m);
  if(selecting)el.setAttribute("aria-pressed","false");
  if(m.count>1){
    el.classList.add("stack");
    el.append(node("span","badge",m.count>99?"99+":m.count));
  }
  el.oncontextmenu=e=>rowMenu(e,m,el);
  el.onclick=()=>selecting?togglePick(el):m.count>1?openCollection(m,el):openBody(m,el);
  return el;
}
async function list(append=false,flat=false){
  const seq=++generation, term=$("search").value.trim();
  $("older").hidden=$("more").hidden=true;
  if(!append){
    $("suggest").hidden=true;
    setUnread(0);
    selecting=flat;
    $("batch").hidden=!flat;
    snippetEpoch++;
    $("selectMode").hidden=$("snippets").hidden=true;
    $("selectMode").textContent=flat?"退出多选":"多选";
    next=null;
    $("rows").replaceChildren();
    $("scroll").scrollTop=0;
    showEmpty("选择一封邮件","可在「设置 → 收信与阅读」中设置已读方式。远程图片已阻止。");
  }
  if(!accounts.length){
    $("coverage").textContent="尚未添加邮箱";
    showEmpty("欢迎使用 Lite Mail","添加邮箱后，收件箱将缓存在这台电脑上。");
    return;
  }
  try{
    const page=await queryPage({before:next,flat:selecting});
    if(seq!==generation)return;
    setUnread(page.unread);
    if(!append)recommend(seq);
    $("coverage").textContent=(term?"仅搜索本地缓存 · ":"本地 ")+page.envelopes+" 封 · 已缓存正文 "+page.cached_bodies+" 封";
    const key=m=>m.grouped&&!selecting?JSON.stringify([m.account_id,m.address]):m.id;
    const seen=new Set(Array.from($("rows").children,x=>key(rowData.get(x))));
    const added=page.items.filter(item=>!seen.has(key(item))).map(row);
    $("rows").append(...added);
    loadSnippets(added);
    next=page.next;
    $("selectMode").hidden=$("snippets").hidden=!$("rows").childElementCount;
    if(selecting)updatePicks();
    $("more").hidden=!next;
    $("older").hidden=view!=="physical"||!!next||!account||!!term||filter!=="all"||!page.envelopes||historyDone;
    if(!$("rows").childElementCount){
      const synced=folder==="INBOX"?accounts.filter(a=>!account||a.account_id===account).every(a=>a.last_refresh!==null):
        !!folderInfo.find(f=>f.name===folder)?.refreshed;
      const empty={unread:"暂无未读邮件",starred:"暂无红旗邮件"}[filter];
      showEmpty(term?"未找到匹配邮件":!synced?"尚无本地缓存":empty||"文件夹为空",
        term?"仅搜索当前筛选范围内的本地发件人、主题和已缓存正文。":"点击刷新可联网同步当前文件夹。");
    }
    return true;
  }catch(e){if(seq===generation)$("notice").textContent=why(e)}
}
const pendingBodies=new Map();
const readingBodies=new Map();
function fetchBody(message){
  if(!pendingBodies.has(message)){
    const request=invoke("body",{message,download:true})
      .finally(()=>pendingBodies.delete(message));
    pendingBodies.set(message,request);
  }
  return pendingBodies.get(message);
}
function bodyMode(){
  try{return localStorage.getItem("bodyMode")==="plain"?"plain":"formatted"}
  catch{return "formatted"}
}
let renderBodyMode=null;
function displayBody(data,seq,formatted){
  renderBodyMode=null;
  $("formatBody").hidden=true;
  $("formatBody").onclick=null;
  $("text").textContent=data.text||"没有可显示的文字，请查看上方附件。";
  if(Array.isArray(data.format)&&data.format.some(run=>run.text.trim())){
    const toggle=$("formatBody");
    toggle.hidden=false;
    renderBodyMode=active=>{
      if(seq!==reading)return;
      if(active){
        // Fixed element and classes only. Mail never supplies HTML, URLs or attributes.
        const doc=document.createDocumentFragment();
        let table,tr,td,tableId,rowId,cellId,center;
        for(const run of data.format){
          const span=document.createElement("span");
          span.textContent=run.text;
          for(const style of ["bold","italic","heading","quote","code","underline","strike"]){
            if(run[style]===true)span.classList.add("mail-"+style);
          }
          if(run.cell){
            const [t,r,c]=run.cell;
            if(!table||tableId!==t){
              table=document.createElement("table");
              doc.append(table);tableId=t;rowId=null;
            }
            if(rowId!==r){tr=table.insertRow();rowId=r;cellId=null}
            if(cellId!==c){td=tr.insertCell();cellId=c}
          }else table=null;
          const parent=table?td:doc;
          if(run.centered){
            if(!center||center.parentNode!==parent){
              center=document.createElement("div");
              center.className="mail-center";
              parent.append(center);
            }
            center.append(span);
          }else{
            center=null;
            parent.append(span);
          }
        }
        $("text").replaceChildren(doc);
      }else $("text").textContent=data.text||"没有可显示的文字，请查看上方附件。";
      toggle.setAttribute("aria-pressed",String(active));
      toggle.textContent=active?"查看纯文本":"查看安全排版";
    };
    toggle.onclick=()=>renderBodyMode(toggle.getAttribute("aria-pressed")!=="true");
    renderBodyMode(formatted);
  }
}
async function openBody(m,el,download=false,explicit=true){
  if(!el.closest("#collection")&&group){closeCollection();current=null}
  if(current!==el)removeReadRow();
  const seq=++reading;
  const autoVersion=explicit&&!m.seen&&scheduleOptions(m.account_id).seen?info(m.account_id)?.version:null;
  showActions(m,el);
  current?.removeAttribute("aria-current");
  current=el;
  el.setAttribute("aria-current","true");
  document.body.classList.add("reading");
  $("empty").hidden=true;
  article.hidden=false;
  if(document.body.classList.contains("single"))$("back").focus();
  article.scrollTop=0;
  $("subject").textContent=m.subject||"无主题";
  $("author").textContent=m.sender||"未知发件人";
  $("meta").textContent=address(m.account_id)+" · "+fmt(m.timestamp_s);
  renderBodyMode=null;
  $("formatBody").hidden=true;
  $("reloadBody").hidden=true;
  $("reloadBody").onclick=null;
  $("formatBody").onclick=null;
  $("formatBody").setAttribute("aria-pressed","false");
  $("formatBody").textContent="查看安全排版";
  $("text").textContent=download?"正在下载正文…":"正在读取本地缓存…";
  $("download").hidden=true;
  const id=m.account_id;
  readingBodies.set(id,(readingBodies.get(id)||0)+1);
  try{
    let data;
    if(!download){
      try{
        data=await invoke("body",{message:m.id,download:false});
      }catch(e){
        if(e.code!=="NOT_CACHED")throw e;
        if(seq!==reading)return;
        $("text").textContent="正在下载正文…";
        // Skip messages passed over while navigating the list.
        await new Promise(resolve=>setTimeout(resolve,180));
        if(seq!==reading)return;
      }
    }
    if(!data)data=await fetchBody(m.id);
    if(seq===reading){
      displayBody(data,seq,bodyMode()==="formatted");
      const reload=$("reloadBody");
      reload.hidden=false;
      reload.disabled=false;
      reload.textContent="重新获取排版";
      reload.title="联网重新下载这封邮件的正文并更新排版缓存";
      reload.onclick=async()=>{
        reload.disabled=true;
        reload.textContent="正在获取排版…";
        try{
          const fresh=await invoke("body",{message:m.id,download:true,reload:true});
          if(seq!==reading)return;
          displayBody(fresh,seq,true);
          $("files").replaceChildren();
          showFiles(m,fresh.files);
          reload.textContent=renderBodyMode?"排版已更新":"此邮件仅有纯文本可用";
        }catch(e){
          if(seq===reading){
            reload.disabled=false;
            reload.textContent="重试获取排版";
            $("actionError").textContent="未能更新排版，已保留原正文。"+why(e);
          }
        }
      };
      showFiles(m,data.files);
      if(autoVersion&&data.text.trim())queueSeen(m,el,seq,autoVersion);
      if(!m.cached){
        m.cached=true;
        loadSnippets([el]);
      }
    }
  }catch(e){
    if(seq!==reading)return;
    $("text").textContent=e.code==="UNSUPPORTED"?"未能提取可阅读的文字，远程图片已阻止。":why(e);
    $("download").hidden=e.code!=="NOT_CACHED"&&!e.retryable;
    $("download").onclick=()=>openBody(m,current,true);
  }finally{
    const remaining=readingBodies.get(id)-1;
    if(remaining)readingBodies.set(id,remaining);
    else readingBodies.delete(id);
  }
}
async function sync(ids,target="INBOX",targets=null){
  if(busy)return;
  busy=true;
  $("refresh").disabled=true;
  $("add").disabled=true;
  $("notice").textContent="正在同步"+folderLabel(target)+"…";
  for(const id of ids){syncErrors.delete(id);syncing.add(id)}
  renderAccounts();
  try{
    const failures=[];
    await Promise.all(ids.map(async id=>{
      try{for(const name of targets?.get(id)||[target])await invoke("refresh",{account:id,folder:name})}
      catch(e){syncErrors.set(id,why(e));failures.push(address(id)+" · "+why(e))}
      finally{syncing.delete(id);renderAccounts()}
    }));
    accounts=await invoke("inboxes");
    $("notice").textContent=failures.join(" / ");
    if(failures.length<ids.length && folder===target && (!account||ids.includes(account))){
      historyDone=false;
      await loadFolders();
      await list();
    }
  }catch(e){$("notice").textContent=why(e)}
  finally{busy=false;$("add").disabled=false;renderAccounts()}
}
$("refresh").onclick=()=>refreshView();
$("older").onclick=async()=>{
  if(!account||busy||next)return;
  const seq=generation,top=$("scroll").scrollTop,count=$("rows").childElementCount;
  busy=true;
  $("older").disabled=$("refresh").disabled=$("add").disabled=true;
  $("notice").textContent="正在加载更早邮件…";
  try{
    const total=await invoke("older",{...versioned(account),folder});
    accounts=await invoke("inboxes");
    $("notice").textContent="";
    if(seq!==generation)return;
    historyDone=total<=50;
    $("notice").textContent=historyDone?"已到达该文件夹最早的邮件。":"已加载更早邮件。";
    loadFolders();
    if(!total){$("older").hidden=true;return}
    // Re-page by date since older UIDs can sort above the previous last row.
    let expected=seq;
    do{
      if(!await list(expected!==seq))return;
      if(++expected!==generation)return;
    }while(next&&$("rows").childElementCount<=count);
    $("scroll").scrollTop=top;
  }catch(e){if(seq===generation)$("notice").textContent=why(e)}
  finally{if($("notice").textContent==="正在加载更早邮件…")$("notice").textContent="";busy=false;$("older").disabled=$("add").disabled=false;renderAccounts()}
};
$("more").onclick=()=>list(true);
$("back").onclick=()=>{
  reading++;
  document.body.classList.remove("reading");
  if(group){const target=group.el;showEmpty("选择一封邮件","");target.focus();if(view==="unread"||filter==="unread")list();return}
  if(removeReadRow()){
    if(!$("rows").childElementCount)list();
    else{
      showEmpty("选择一封邮件","已更新筛选结果。");
      $("rows").firstElementChild.focus({preventScroll:true});
    }
    return;
  }
  current?.focus({preventScroll:true});
};

$("search").oninput=e=>{
  clearTimeout(timer);
  if(selecting)selectRows(false);
  $("selectMode").hidden=true;
  generation++;
  $("more").hidden=true;
  if(!e.isComposing&&!composing)timer=setTimeout(()=>list(),180);
};
$("add").onclick=$("start").onclick=()=>{if(!busy)dialog.showModal()};
$("cancel").onclick=()=>dialog.close();
const fields=form.elements;
function providerDomain(address){
  const domain=address.toLowerCase().split("@")[1];
  return ["qq.com","163.com","126.com","yeah.net"].includes(domain)?domain:null;
}
const supported=$("hosts").textContent;
function usesOAuth(address){
  return /@(gmail\.com|googlemail\.com|outlook\.com|hotmail\.com|live\.com)$/i.test(address);
}
function updateHosts(){
  const domain=providerDomain(fields.address.value);
  const oauth=usesOAuth(fields.address.value);
  const custom=!domain&&!oauth&&fields.address.validity.valid&&fields.address.value!=="";
  const manual=$("manualServers");
  if(manual.hidden===custom)fields.code.value="";
  manual.hidden=manual.disabled=!custom;
  fields.code.disabled=oauth;
  fields.code.closest("label").hidden=oauth;
  fields.code.closest("label").nextElementSibling.hidden=oauth;
  $("save").textContent=oauth?"在浏览器中授权":"保存并同步";
  if(oauth){
    fields.code.value="";
    $("hosts").textContent="邮件和令牌请求使用所选连接。授权页使用系统浏览器自己的网络设置。重新授权时请使用已保存的连接方式和地址。";
    return;
  }
  if(custom){
    $("hosts").textContent="收发共用登录名和授权码。请核对两台服务器，保存后将向所填服务器登录。";
    return;
  }
  $("hosts").textContent=domain?"收信 imap."+domain+" · 993　发信 smtp."+domain+" · 465":supported;
}
fields.address.oninput=updateHosts;
fields.smtpSecurity.onchange=()=>{
  const port=fields.smtpPort;
  if(port.value==="465"||port.value==="587")port.value=fields.smtpSecurity.value==="starttls"?"587":"465";
};
function manualProxy(mode){return mode==="socks5"||mode==="http_connect"}
function clearProxyInput(key){
  $(key+"User").value=$(key+"Pass").value="";
}
function proxyInput(key){
  const username=$(key+"User").value,password=$(key+"Pass").value;
  if(!username&&!password)return null;
  if(!username||!password||username.includes(":")){
    $(key==="add"?"problem":"configError").textContent="请同时填写代理用户名和密码，用户名不能含冒号。";
    return false;
  }
  return {username,password};
}
function updateProxy(){
  const manual=manualProxy(fields.mode.value);
  $("addSystem").hidden=fields.mode.value!=="system";
  $("proxyLine").hidden=$("addAuth").hidden=!manual;
  fields.proxy.required=manual;
  if(!manual)fields.proxy.value="";
  clearProxyInput("add");
}
fields.mode.onchange=updateProxy;
fields.proxy.oninput=()=>clearProxyInput("add");
dialog.onclose=()=>{form.reset();updateProxy();updateHosts();$("problem").textContent=""};
dialog.oncancel=e=>{if($("save").disabled)e.preventDefault()};
form.onsubmit=async e=>{
  e.preventDefault();
  if($("save").disabled)return;
  const oauth=usesOAuth(fields.address.value);
  const custom=!oauth&&!providerDomain(fields.address.value);
  const proxyAuth=proxyInput("add");
  if(proxyAuth===false)return;
  $("save").disabled=$("cancel").disabled=true;
  $("problem").textContent="";
  try{
    if(oauth)$("problem").textContent="请在浏览器中完成授权。等待时间最多 3 分钟。";
    let call;
    const args={address:fields.address.value,mode:fields.mode.value,proxy:fields.proxy.value.trim(),proxyAuth};
    if(oauth)call=invoke("add_oauth",args);
    else{
      args.code=fields.code.value;
      if(custom)args.servers={
        login:fields.login.value.trim(),
        imap_host:fields.imapHost.value.trim(),imap_port:fields.imapPort.valueAsNumber,
        smtp_host:fields.smtpHost.value.trim(),smtp_port:fields.smtpPort.valueAsNumber,
        smtp_starttls:fields.smtpSecurity.value==="starttls"
      };
      call=invoke(custom?"add_custom":"add_provider",args);
    }
    clearProxyInput("add");
    fields.code.value="";
    const id=await call;
    dialog.close();
    accounts=await invoke("inboxes");
    choose(id);
    await sync([id]);
  }catch(e){$(dialog.open?"problem":"notice").textContent=oauth&&e.code==="UNSUPPORTED"?"请先配置该服务商的桌面 OAuth 客户端 ID。":why(e)}
  finally{fields.code.value="";$("save").disabled=$("cancel").disabled=false}
};

window.addEventListener("DOMContentLoaded",async()=>{
  try{
    accounts=await invoke("inboxes");
    renderAccounts();
    await list();
    document.body.dataset.ready="true";
    window.dispatchEvent(new Event("inboxready"));
  }catch(e){$("hint").textContent="无法打开本地邮箱";$("notice").textContent=why(e)}
});
