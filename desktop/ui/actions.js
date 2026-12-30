"use strict";
let composing=false, edited=null, testing=0;
function ask(title,note){
  $("question").textContent=title;
  $("warning").textContent=note;
  $("confirm").returnValue="";
  $("no").onclick=()=>$("confirm").close("no");
  $("yes").onclick=()=>$("confirm").close("yes");
  return new Promise(resolve=>{
    $("confirm").onclose=()=>resolve($("confirm").returnValue==="yes");
    $("confirm").showModal();
  });
}
const info=id=>accounts.find(a=>a.account_id===id);
function versioned(id){return {account:id,version:info(id).version}}
function connection(remove=false){
  const auth=remove?null:proxyInput("edit");
  if(auth===false)return null;
  const proxyChange=auth?{set:auth}:$("forgetProxy").checked?"clear":"keep";
  return {account:edited.account_id,version:edited.version,mode:$("mode").value,proxy:$("proxy").value.trim(),proxyChange};
}
function resetTest(){
  testing++;
  $("probeResult").textContent="IMAP　未测试\nSMTP　未测试";
  $("configError").textContent="";
  $("probe").disabled=false;
  const mode=$("mode").value;
  $("editSystem").hidden=mode!=="system";
  $("endpoint").hidden=$("editAuth").hidden=!manualProxy(mode);
  if($("endpoint").hidden)$("proxy").value="";
  const saved=edited.proxy_auth&&mode===edited.route&&$("proxy").value.trim()===edited.proxy;
  $("forgetLine").hidden=!saved;
  if(!saved)$("forgetProxy").checked=false;
  $("editPass").placeholder=$("editUser").placeholder=saved?"留空保留原凭据":"可选";
}
function dirtyConfig(){
  return $("mode").value!==edited.route||$("proxy").value.trim()!==edited.proxy||!!$("secret").value||!!$("editUser").value||!!$("editPass").value||$("forgetProxy").checked;
}
async function leaveSettings(){
  if(!dirtyConfig()||await ask("放弃连接设置的改动？","已保存的配置保持不变。"))$("config").close();
}
function cancelSettings(event){event.preventDefault();leaveSettings()}
$("config").oncancel=cancelSettings;
function selectAccount(){
  edited=info($("which").value);
  $("cacheStatus").textContent="";
  $("cacheLimit").value=String(edited.cache_mib);
  $("last").textContent=edited.last_refresh===null?"尚未同步":"最近同步 "+fmt(edited.last_refresh);
  $("mode").value=edited.route;
  const servers=edited.servers;
  clearProxyInput("edit");
  $("forgetProxy").checked=false;
  $("serverSummary").textContent="登录名　"+servers.login+"\nIMAP　"+servers.imap_host+":"+servers.imap_port+" · TLS\nSMTP　"+servers.smtp_host+":"+servers.smtp_port+(servers.smtp_starttls?" · STARTTLS":" · TLS");
  $("proxy").value=edited.proxy;
  $("secret").value="";
  $("renew").hidden=usesOAuth(edited.address);
  resetTest();
}
$("settings").onclick=()=>{
  $("which").replaceChildren(...accounts.map(a=>new Option(a.address,a.account_id)));
  $("which").value=account||accounts[0].account_id;
  selectAccount();
  $("config").showModal();
};
$("which").onchange=async()=>{
  if(dirtyConfig()&&!await ask("放弃当前账号的改动？","切换账号将清除未保存的连接设置。")){
    $("which").value=edited.account_id;return;
  }
  selectAccount();
};
$("mode").onchange=$("proxy").oninput=()=>{clearProxyInput("edit");resetTest()};
$("secret").oninput=resetTest;
$("editUser").oninput=$("editPass").oninput=()=>{$("forgetProxy").checked=false;resetTest()};
$("forgetProxy").onchange=()=>{clearProxyInput("edit");resetTest()};
$("dismiss").onclick=leaveSettings;
$("config").onclose=()=>{testing++;clearProxyInput("edit");$("secret").value=""};
$("probe").onclick=async()=>{
  const candidate=connection();
  if(!candidate)return;
  const seq=++testing;
  $("probe").disabled=true;
  $("probeResult").textContent="正在测试 IMAP 和 SMTP…";
  const results=await Promise.all([false,true].map(async smtp=>{
    const title=smtp?"SMTP":"IMAP";
    try{
      const ms=await invoke("probe",{...candidate,smtp});
      return title+"　TLS 握手成功 · "+ms+" ms";
    }catch(e){return title+"　"+why(e)}
  }));
  if(seq===testing){$("probe").disabled=false;$("probeResult").textContent=results.join("\n")}
};
async function commitSettings(remove){
  const cfg=connection(remove);
  if(!cfg)return;
  if(remove&&!await ask("移除本地账号？",edited.address+"\n仅清理本机缓存、凭据和发送记录，不删除服务器邮件。请先处理未发送草稿。"))return;
  testing++;
  const controls=$("config").querySelectorAll("input,button,select");
  controls.forEach(el=>el.disabled=true);
  $("config").oncancel=e=>e.preventDefault();
  try{
    const code=$("secret").value||null;
    $("secret").value="";
    await invoke(remove?"remove_account":"configure",remove?{account:cfg.account,version:cfg.version}:{...cfg,code});
    syncErrors.delete(cfg.account);
    accounts=await invoke("inboxes");
    $("config").close();
    if(remove){forgetSchedule(cfg.account);choose(null)}
    else{renderAccounts();$("notice").textContent="已保存。下次刷新将使用新的连接设置。";restoreSchedule(cfg.account,false)}
  }catch(e){
    $("configError").textContent=e.code==="ROUTE_BLOCKED"?"请先关闭写信窗口，再修改账号。":why(e);
    if(e.code==="ACCOUNT_CHANGED"){accounts=await invoke("inboxes");renderAccounts();$("config").close();$("notice").textContent=why(e)}
  }finally{controls.forEach(el=>el.disabled=false);$("config").oncancel=cancelSettings}
}
$("apply").onclick=()=>commitSettings(false);
$("remove").onclick=()=>commitSettings(true);
$("setLimit").onclick=async()=>{
  const {account_id:id,version,address}=edited,mib=Number($("cacheLimit").value);
  if(mib&&!await ask("应用正文缓存上限？",address+"\n将优先移除较早缓存的正文与排版。超出上限的正文须重新下载，不影响服务器邮件和草稿。"))return;
  $("setLimit").disabled=true;
  try{
    const count=await invoke("cache_limit",{account:id,version,mib});
    if(info(id))info(id).cache_mib=mib;
    if(edited.account_id===id)$("cacheStatus").textContent="上限已更新，清理了 "+count+" 封正文。";
    if(count&&(!account||account===id))await list();
  }catch(e){$("cacheStatus").textContent=why(e)}
  finally{$("setLimit").disabled=false}
};
$("clearBodies").onclick=async()=>{
  const {account_id:id,version,address}=edited;
  if(!await ask("清理本机正文缓存？",address+"\n将清除该账号所有文件夹的本地正文，离线时无法阅读或搜索这些正文。再次打开时会尝试联网下载。\n保留邮件列表、附件索引、草稿和发送记录，不影响服务器邮件。"))return;
  if(readingBodies.has(id)){
    $("cacheStatus").textContent="正在读取该账号的正文，请稍后再试。";
    return;
  }
  const controls=[...$("config").querySelectorAll("input,button,select")].filter(el=>!el.disabled);
  controls.forEach(el=>el.disabled=true);
  $("config").oncancel=e=>e.preventDefault();
  $("cacheStatus").textContent="正在清理…";
  try{
    const count=await invoke("clear_cached_bodies",{account:id,version});
    $("cacheStatus").textContent=count?"已清理 "+count+" 封邮件的本地正文。":"该账号没有缓存正文。";
    if(!account||account===id)await list();
  }catch(e){
    $("cacheStatus").textContent=e.code==="ROUTE_BLOCKED"?"正在下载正文，请稍后再试。":why(e);
  }finally{
    controls.forEach(el=>el.disabled=false);
    $("config").oncancel=cancelSettings;
  }
};

const messageControls=["seen","starred","move","archive","trash"];
$("rules").onclick=async()=>{
  if(!account||selecting||busy)return;
  const target=versioned(account),dlg=$("ruleDialog"),select=$("ruleList");
  let rules=[];
  const update=async(edit=null,selected="")=>{
    const data=await invoke("rules",{...target,edit});
    if(target.account!==account)return;
    rules=data;
    select.replaceChildren(new Option("新建分类",""),...rules.map(r=>new Option(r.label,r.label)));
    select.value=selected;
    select.onchange();
  };
  select.onchange=()=>{
    const rule=rules.find(r=>r.label===select.value);
    $("ruleLabel").value=select.value;
    $("ruleLabel").readOnly=!!rule;
    $("ruleSubject").value=rule?.subject||"";
    $("ruleSender").value=rule?.sender||"";
    $("ruleRemove").disabled=$("ruleView").disabled=!rule;
    $("ruleStatus").textContent="至少填写一个条件。填写两项时需同时满足。";
  };
  const change=async(remove)=>{
    const label=$("ruleLabel").value.trim();
    if(!remove&&!select.value&&rules.some(r=>r.label===label)){
      $("ruleStatus").textContent="分类已存在，请从上方选择后修改。";return;
    }
    try{
      await update(remove?{Remove:label}:{Save:{label,sender:$("ruleSender").value.trim(),subject:$("ruleSubject").value.trim()}},remove?"":label);
      $("ruleStatus").textContent=remove?"已删除":"已保存";
      if(account===target.account)await list();
    }catch(e){$("ruleStatus").textContent=why(e)}
  };
  $("ruleClose").onclick=()=>dlg.close();
  $("ruleSave").onclick=()=>change(false);
  $("ruleRemove").onclick=()=>change(true);
  $("ruleView").onclick=()=>{dlg.close();$("search").value="分类："+select.value;list()};
  try{
    await update();
    if(target.account!==account)return;
    $("ruleOwner").textContent=address(account);
    dlg.showModal();
  }catch(e){$("notice").textContent=why(e)}
};
$("manageFolders").onclick=async()=>{
  if(!account||busy||selecting)return;
  const target=versioned(account),source=folder;
  const dlg=$("folderDialog"),op=$("folderAction"),name=$("folderName");
  $("folderScope").textContent=address(account)+" · "+folderLabel(source);
  op.value="create";
  op.options[1].disabled=op.options[2].disabled=source==="INBOX";
  op.onchange=()=>{
    const deleting=op.value==="delete_empty";
    $("folderInput").hidden=name.disabled=deleting;
    name.value=op.value==="rename"?folderLabel(source):"";
    $("folderApply").textContent=deleting?"继续删除":op.value==="rename"?"重命名":"新建";
    $("folderHint").textContent=deleting?"仅允许删除空的普通文件夹。":"仅支持顶层文件夹。可使用中文和空格。";
  };
  op.onchange();
  dlg.returnValue="";
  dlg.showModal();
  await new Promise(resolve=>{dlg.onclose=resolve});
  if(dlg.returnValue!=="apply")return;
  const action=op.value;
  if(action==="delete_empty"&&!await ask("永久删除文件夹「"+folderLabel(source)+"」？",
      address(target.account)+"\n此操作不可撤销。检查后新到的邮件也可能被服务器删除。"))return;
  if(account!==target.account||folder!==source)return;
  $("manageFolders").disabled=true;
  try{
    const dest=await invoke("edit_folder",{...target,source,action,name:name.value});
    directorySource=null;
    if(account===target.account&&folder===source)choose(account,dest||"INBOX");
  }catch(e){
    if(account===target.account)$("notice").textContent=e.code==="UNSUPPORTED"?
      "无法修改特殊目录、子目录或含子目录的文件夹。删除前请先移走所有邮件。":why(e)+" 请刷新核对文件夹。";
  }finally{$("manageFolders").disabled=false}
};
const pendingSeen=new Set();
let manualThrough=0;
function changeMessage(target,message,action,value,destination=null){
  return invoke("change_message",{...target,message,action,value,destination});
}
async function chooseDestination(m,el){
  const folders=await invoke("folders",{account:m.account_id});
  if(el&&(current!==el||!el.isConnected))return;
  const names=new Set(["INBOX",...folders.map(f=>f.name)]);
  names.delete(m.folder||folder);
  if(!names.size){
    $(el?"actionError":"notice").textContent="没有其他可用文件夹，请刷新邮箱后重试。";
    return;
  }
  const picker=$("moveDialog"),select=$("destination");
  $("moveScope").textContent=address(m.account_id)+" · "+(m.subject||"无主题");
  select.replaceChildren(new Option("请选择文件夹",""),...[...names].map(n=>new Option(folderLabel(n),n)));
  picker.returnValue="";
  picker.showModal();
  return new Promise(resolve=>{
    picker.onclose=()=>resolve(picker.returnValue==="move"?select.value:null);
  });
}
// Keep the current message readable until the user leaves the unread view.
function removeReadRow(){
  if(group||(filter!=="unread"&&view!=="unread")||!current||!rowData.get(current)?.seen)return false;
  current.remove();
  current=null;
  return true;
}
function flagLabel(m){return m.starred?"取消红旗":"标红旗"}
function showFlag(m){
  const button=$("starred");
  button.title=flagLabel(m);
  button.setAttribute("aria-label",button.title);
  button.setAttribute("aria-pressed",String(m.starred));
  button.querySelector("span").textContent=button.title;
}
function queueSeen(m,el,seq,version){
  // Hide only the dot while the read is provisional. A newer open owns its own dot.
  el.dataset.reading=String(seq);
  const restoreDot=()=>{
    if(el.dataset.reading===String(seq))delete el.dataset.reading;
  };
  setTimeout(async()=>{
    if(seq!==reading||seq<=manualThrough||current!==el||!el.isConnected||m.seen||
       pendingSeen.has(m.id)||document.hidden||!article.getClientRects().length||
       document.querySelector("dialog[open]")||info(m.account_id)?.version!==version||
       !scheduleOptions(m.account_id).seen)return restoreDot();
    pendingSeen.add(m.id);
    messageControls.forEach(k=>$(k).disabled=true);
    try{
      const flags=await changeMessage({account:m.account_id,version},m.id,"seen",true);
      const previous=m.seen;
      [m.seen,m.starred]=flags;
      if(el.isConnected)updateCounts(m,previous);
      if(el.isConnected){
        if(!group&&(filter==="unread"||view==="unread")&&m.seen&&(current!==el||!document.body.classList.contains("reading"))){
          if(current===el)showEmpty("选择一封邮件","已更新筛选结果。");
          el.remove();
          if(!$("rows").childElementCount)await list();
          else if(selecting)updatePicks();
        }
        else{
          el.classList.toggle("unread",!m.seen);
          el.classList.toggle("flagged",m.starred);
          const flag=el.querySelector(".flag");
          if(flag){
            flag.classList.toggle("raised",m.starred);
            flag.textContent=m.starred?"⚑":"⚐";
          }
          renderInfo(el,m);
          if(current===el){
            $("seen").textContent=m.seen?"标为未读":"标为已读";
            showFlag(m);
          }
        }
      }
    }catch(e){
      if(current===el)$("actionError").textContent="自动标记已读失败。"+why(e)+" 请刷新核对。";
      return;
    }finally{
      restoreDot();
      pendingSeen.delete(m.id);
      if(current===el)messageControls.forEach(k=>$(k).disabled=false);
    }
    try{
      accounts=await invoke("inboxes");
      renderAccounts();
      loadFolders();
    }catch(e){$("notice").textContent=why(e)}
  },200);
}
$("threadClose").onclick=()=>$("threadBox").close();
$("threadBox").onclose=()=>$("threadItems").replaceChildren();
async function showThread(m,el){
  try{
    const items=await invoke("conversation",{account:m.account_id,message:m.id});
    if(current!==el||!el.isConnected)return;
    $("threadInfo").textContent=address(m.account_id)+" · 已缓存 "+items.length+" 封 · 按时间排列";
    $("threadItems").replaceChildren(...items.map(item=>{
      const card=document.createElement("details"),title=document.createElement("summary"),text=document.createElement("pre");
      title.textContent=(item.id===m.id?"当前 · ":"")+fmt(item.timestamp)+" · "+folderLabel(item.folder)+" · "+item.sender+" · "+item.subject;
      card.append(title,text);
      card.ontoggle=async()=>{
        if(!card.open){text.textContent="";return}
        try{
          const data=await invoke("body",{message:item.id,download:false});
          if(card.open)text.textContent=data.text||"没有可显示的文字。";
        }catch(e){text.textContent=why(e)}
      };
      card.open=item.id===m.id;
      return card;
    }));
    $("threadBox").showModal();
  }catch(e){if(current===el)$("actionError").textContent=why(e)}
}
function showActions(m,el,reset=true){
  $("thread").onclick=()=>showThread(m,el);
  if(reset){
    $("files").replaceChildren();
    $("reply").disabled=$("replyAll").disabled=$("forward").disabled=true;
  }
  $("actionError").textContent="";
  $("tools").hidden=false;
  $("seen").textContent=m.seen?"标为未读":"标为已读";
  showFlag(m);
  for(const kind of ["reply","replyAll","forward"])$(kind).onclick=()=>launch(m.account_id,kind,m.id);
  const controls=messageControls;
  for(const action of controls){
    $(action).disabled=pendingSeen.has(m.id);
    $(action).onclick=async()=>{
      manualThrough=reading;
      const move=action==="archive"||action==="trash"||action==="move";
      if(move&&action!=="move"&&!await ask(action==="archive"?"移至服务器归档文件夹？":"移至废纸篓？",
        address(m.account_id)+"\n"+(m.subject||"无主题")))return;
      if(current!==el)return;
      controls.forEach(k=>$(k).disabled=true);
      $("actionError").textContent="";
      try{
        const target=versioned(m.account_id);
        const destination=action==="move"?await chooseDestination(m,el):null;
        if(action==="move"&&(!destination||current!==el||!el.isConnected))return;
        const result=await changeMessage(target,m.id,action,move||!m[action],destination);
        if(el.isConnected){
          if(group||view!=="physical"||move&&$("rows").querySelector(".stack")){
            await list();
          }else if(move){
            if(!m.seen)setUnread(Math.max(0,parseInt($("count").textContent)-1));
            const adjacent=el.nextElementSibling||el.previousElementSibling;
            el.remove();
            if(current===el){if(adjacent)openBody(rowData.get(adjacent),adjacent,false,false);else await list()}
          }else{
            const previous=m.seen;
            [m.seen,m.starred]=result;
            updateCounts(m,previous);
            if((filter==="unread"&&m.seen)||(filter==="starred"&&!m.starred)){
              el.remove();
              if(!$("rows").childElementCount)await list();
              else if(current===el)showEmpty("选择一封邮件","已更新筛选结果。");
            }else{
              const updated=row(m);
              el.replaceWith(updated);
              if(current===el){current=updated;updated.setAttribute("aria-current","true");showActions(m,updated,false)}
            }
          }
        }
        accounts=await invoke("inboxes");
        renderAccounts();
        loadFolders();
      }catch(e){if(current===el)$("actionError").textContent=action==="archive"&&e.code==="UNSUPPORTED"?
        "服务器不支持移动，或无法确定唯一的归档文件夹。":action==="move"&&e.code==="UNSUPPORTED"?
        "服务器不支持移动，或目标文件夹不可用。请刷新邮箱后重试。":why(e)+" 请刷新核对后重试。"}
      finally{if(current===el)controls.forEach(k=>$(k).disabled=false)}
    };
  }
}
function showFiles(m,files){
  $("reply").disabled=$("replyAll").disabled=$("forward").disabled=false;
  for(const file of files){
    const button=node("button","",file.name+" · "+file.size+" 字节　另存为");
    button.onclick=async()=>{
      button.disabled=true;
      try{
        const size=await invoke("download_file",{message:m.id,part:file.part});
        button.textContent=file.name+" · 已保存 "+size+" 字节";
      }catch(e){if(e.code!=="CANCELLED"&&current?.dataset.mid===m.id)$("actionError").textContent=why(e)}
      finally{button.disabled=false}
    };
    $("files").append(button);
  }

}
async function launch(id,kind,message=null,revision=null){
  try{
    await invoke("compose",{start:{...versioned(id),kind,message,revision}});
  }catch(e){$("notice").textContent=e.code==="ROUTE_BLOCKED"?"请先处理已打开的写信窗口。":why(e)}
}
$("write").onclick=()=>{
  if(account||accounts.length===1)return launch(account||accounts[0].account_id,"new");
  $("senders").replaceChildren(...accounts.map(a=>{
    const b=node("button","",a.address);
    b.onclick=()=>{$("identity").close();launch(a.account_id,"new")};
    return b;
  }));
  $("identity").showModal();
};
$("dismissIdentity").onclick=()=>$("identity").close();
$("dismissLibrary").onclick=()=>$("library").close();
const labels={draft:"本地草稿",failed:"发送失败",unknown:"可能已发送，请先检查已发送文件夹",sending:"提交中",accepted:"邮件已提交"};
async function library(){
  $("libraryScope").textContent=address(account)||"全部账号";
  $("entries").textContent="读取中…";
  try{
    const entries=await invoke("drafts",{account});
    $("entries").replaceChildren();
    for(const d of entries){
      const canEdit=d.editable;
      const el=node(canEdit?"button":"div","record",d.subject||"无主题");
      el.append(node("small",d.status==="unknown"?"error":"",address(d.account)+" · "+labels[d.status]+(d.detail?"\n"+d.detail:"")));
      if(canEdit)el.onclick=()=>{$("library").close();launch(d.account,"draft",d.id,d.revision)};
      $("entries").append(el);
      if(d.operation&&["accepted","unknown"].includes(d.status)){
        const row=node("div","actions",""),note=node("small","",""),check=node("button","","核对已发送副本"),save=node("button","","保存副本");
        save.hidden=true;
        async function inspect(write){
          check.disabled=save.disabled=true;
          try{
            if(write&&!await ask("保存到服务器已发送文件夹？","服务器可能延迟归档，手动保存可能产生重复副本。此操作不会再次发信。"))return;
            save.hidden=true;
            note.textContent="正在核对…";
            const found=await invoke("sent_copy",{...versioned(d.account),operation:d.operation,save:write});
            note.textContent=found?"已找到或保存副本，投递状态以发送记录为准。":"未找到相同邮件编号，不能据此判断投递失败。";
            save.hidden=found||d.status!=="accepted";
          }catch(e){note.textContent=write?"副本未确认，请稍后核对。":why(e)}
          finally{check.disabled=save.disabled=false}
        }
        check.onclick=()=>inspect(false);
        save.onclick=()=>inspect(true);
        row.append(note,check,save);
        $("entries").append(row);
      }
    }
    if(!entries.length)$("entries").textContent="暂无草稿和发送记录";
  }catch(e){$("entries").textContent=why(e)}
}
$("drafts").onclick=()=>{$("library").showModal();library()};
window.draftsChanged=()=>{if($("library").open)library()};
$("search").oncompositionstart=()=>{composing=true;clearTimeout(timer)};
$("search").oncompositionend=()=>{composing=false;clearTimeout(timer);timer=setTimeout(()=>list(),180)};
document.addEventListener("keydown",e=>{
  if(e.key==="Escape"&&document.querySelector(":popover-open"))return;
  if(e.isComposing||composing||e.keyCode===229||document.querySelector("dialog[open]"))return;
  if(e.ctrlKey&&["f","n"].includes(e.key.toLowerCase())){
    e.preventDefault();
    if(e.key.toLowerCase()==="n")$("write").click();
    else{
      if(document.body.matches(".single.reading"))$("back").click();
      $("search").focus();
    }
  }else if(e.key==="Escape"&&document.body.matches(".single.reading")){
    e.preventDefault();$("back").click();
  }else if(e.key==="Escape"&&selecting){
    e.preventDefault();selectRows(false);
  }else if(e.key==="Escape"&&$("search").value){
    e.preventDefault();clearTimeout(timer);$("search").value="";list();
  }
});

// The attachment index contains metadata only. Download still requires a native picker.
(()=>{
  const panel=$("fileDialog"), search=$("fileSearch"), entries=$("fileList");
  let seq=0, cursor=null, pending, scope=null;
  function entry(file){
    const row=node("div","entry","");
    const size=file.size<1024?file.size+" B":file.size<1048576?
      Math.ceil(file.size/1024)+" KiB":(file.size/1048576).toFixed(1)+" MiB";
    const save=node("button","","另存为");
    const error=node("small","error","");
    row.append(node("strong","",file.name+" · "+size),
      node("small","",(file.subject||"无主题")+" · "+(file.sender||"未知发件人")),
      node("small","",address(file.account)+" / "+folderLabel(file.folder)+" · "+fmt(file.stamp)),save,error);
    save.onclick=async()=>{
      save.disabled=true;
      error.textContent="";
      try{
        await invoke("download_file",{message:file.message,part:file.part});
        save.textContent="已保存";
      }catch(e){if(e.code!=="CANCELLED")error.textContent=why(e)}
      finally{save.disabled=false}
    };
    return row;
  }
  async function load(append=false){
    const ticket=++seq;
    $("fileNext").hidden=true;
    if(!append){cursor=null;entries.replaceChildren();entries.scrollTop=0}
    $("fileInfo").textContent="正在查询本地附件信息…";
    try{
      const data=await invoke("known_files",{account:scope,term:search.value.trim(),before:cursor});
      if(ticket!==seq||!panel.open)return;
      const batch=data.slice(0,50),last=batch.at(-1);
      entries.append(...batch.map(entry));
      cursor=data.length>50?[last.stamp,last.message,last.part]:null;
      $("fileNext").hidden=!cursor;
      $("fileInfo").textContent=entries.childElementCount?
        "已列出 "+entries.childElementCount+" 个附件 · 另存时联网下载":"没有匹配的附件。打开邮件后会记录附件信息。";
    }catch(e){if(seq===ticket)$("fileInfo").textContent=why(e)}
  }
  $("fileCenter").onclick=()=>{
    scope=account;
    $("fileScope").textContent=(address(scope)||"所有账号")+" · 所有文件夹 · 仅包含已识别的附件";
    search.value="";
    panel.showModal();
    search.focus();
    load();
  };
  search.oninput=e=>{
    seq++;
    clearTimeout(pending);
    $("fileNext").hidden=true;
    if(!e.isComposing)pending=setTimeout(()=>load(),180);
  };
  $("fileNext").onclick=()=>load(true);
  $("fileDone").onclick=()=>panel.close();
  panel.onclose=()=>{seq++;clearTimeout(pending);entries.replaceChildren();search.value=""};
})();

const pickedRows=()=>[...$("rows").querySelectorAll('[aria-pressed="true"]')];
function updatePicks(){
  const count=pickedRows().length;
  $("picked").textContent="已选 "+count+" / 50";
  $("applyBatch").disabled=busy||!count;
  $("clearPicks").disabled=!count;
  $("pickPage").textContent="选前 "+Math.min(50,$("rows").childElementCount)+" 封";
}
function togglePick(el){
  if(batchRunning)return;
  const add=el.getAttribute("aria-pressed")!=="true";
  if(add&&pickedRows().length>=50){
    $("picked").textContent="最多选 50 封";
    return;
  }
  el.setAttribute("aria-pressed",String(add));
  updatePicks();
}
function selectRows(active){
  if(active&&removeReadRow()&&!$("rows").childElementCount){list();return}
  if(active&&$("rows").querySelector(".stack")){
    list(false,true);return;
  }
  if(!active&&selecting&&[...$("rows").children].some(el=>rowData.get(el).grouped)){
    list();return;
  }
  selecting=active;
  $("batch").hidden=!active;
  $("selectMode").textContent=active?"退出多选":"多选";
  if(active)showEmpty("批量整理邮件","选择最多 50 封邮件，再选择标记、归档或移动操作。");
  else showEmpty("选择一封邮件","可在「设置 → 收信与阅读」中设置已读方式。远程图片已阻止。");
  for(const el of $("rows").children){
    el.removeAttribute("aria-current");
    if(active)el.setAttribute("aria-pressed","false");
    else el.removeAttribute("aria-pressed");
  }
  updatePicks();
}
$("selectMode").onclick=()=>{if(!batchRunning)selectRows(!selecting)};
$("pickPage").onclick=()=>{
  [...$("rows").children].forEach((el,i)=>el.setAttribute("aria-pressed",String(i<50)));
  updatePicks();
};
$("clearPicks").onclick=()=>{
  for(const el of pickedRows())el.setAttribute("aria-pressed","false");
  updatePicks();
};
document.addEventListener("keydown",e=>{
  if(!selecting||e.isComposing||composing||document.querySelector("dialog[open]")||e.target===$("search"))return;
  if(e.ctrlKey&&e.key.toLowerCase()==="a"){e.preventDefault();$("pickPage").click()}
});
$("applyBatch").onclick=async()=>{
  if(batchRunning||!selecting||busy)return;
  const selected=pickedRows();
  if(!selected.length||selected.length>50)return;
  const choice=$("batchAction").value;
  const moving=["archive","trash","move"].includes(choice);
  const action=choice.endsWith("starred")?"starred":"seen",value=!choice.startsWith("un");
  const groups=new Map();
  for(const el of selected){
    const m=rowData.get(el);
    const key=JSON.stringify([m.account_id,m.folder]);
    if(!groups.has(key))groups.set(key,[]);
    groups.get(key).push(el);
  }
  const batches=[...groups.values()].map(rows=>{
    const m=rowData.get(rows[0]);
    return {target:versioned(m.account_id),name:address(m.account_id)+" · "+folderLabel(m.folder),folder:m.folder,rows};
  });
  const scope=batches.map(({name,rows})=>name+" · "+rows.length+" 封").join("\n");
  const label=$("batchAction").selectedOptions[0].textContent;
  const seq=generation;
  batchRunning=true;
  const progress=$("batchProgress");
  let stop=false,done=0,attempted=0,reason="";
  try{
    if(choice==="move"){
      for(const b of batches){
        b.destination=await chooseDestination({account_id:b.target.account,folder:b.folder,subject:b.rows.length+" 封邮件"},null);
        if(!b.destination||seq!==generation)return;
      }
    }
    const destinations=choice==="move"?batches.map(b=>b.name+" · "+b.rows.length+" 封 → "+folderLabel(b.destination)).join("\n"):scope;
    if(!await ask(label+"（"+selected.length+" 封）？",destinations+(moving?"\n将移动服务器上的邮件。刷新目标文件夹后可查看。":"\n此操作会修改服务器上的邮件标记。")))return;
    if(seq!==generation||!selecting||busy)return;
    const cancel=()=>{stop=true;$("stopBatch").disabled=true};
    $("stopBatch").disabled=false;
    $("stopBatch").hidden=groups.size<2;
    $("stopBatch").onclick=cancel;
    progress.oncancel=e=>{e.preventDefault();cancel()};
    progress.showModal();
    for(const {target,name,rows,destination} of batches){
      if(stop)break;
      attempted+=rows.length;
      $("batchStatus").textContent="正在处理 "+name+" · 已确认 "+done+" / "+selected.length;
      try{
        if(moving){
          const moved=new Set(await invoke("batch_move",{...target,messages:rows.map(el=>el.dataset.mid),action:choice,destination}));
          for(const el of rows)if(moved.has(el.dataset.mid)){el.remove();done++}
          continue;
        }
        const result=await invoke("batch_flags",{...target,messages:rows.map(el=>el.dataset.mid),action,value});
        const confirmed=new Map(result.map(([mid,seen,starred])=>[mid,{seen,starred}]));
        for(const el of rows){
          const m=rowData.get(el),flags=confirmed.get(m.id);
          if(!flags)continue;
          done++;
          const previous=m.seen;
          Object.assign(m,flags);
          updateCounts(m,previous);
          if((filter==="unread"&&m.seen)||(filter==="starred"&&!m.starred))el.remove();
          else el.replaceWith(row(m));
        }
      }catch(e){if(!reason)reason=why(e)}
    }
    const left=selected.length-done;
    if(!left)selectRows(false);else updatePicks();
    $("notice").textContent="已确认 "+done+" 封。"+
      (attempted<selected.length?"已停止，剩余 "+(selected.length-attempted)+" 封未提交。":"")+
      (attempted>done?(attempted-done)+" 封未确认，请先刷新核对。"+reason:"")+
      (left?"其余邮件已保留选择。":"");
    if(!$("rows").childElementCount||(!left&&(moving||view!=="physical")))await list();
    accounts=await invoke("inboxes");
    renderAccounts();
    loadFolders();
  }catch(e){$("notice").textContent=why(e)+" 请刷新核对。"}
  finally{if(progress.open)progress.close();batchRunning=false}
};
