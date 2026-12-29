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
function connection(){
  return {account:edited.account_id,version:edited.version,mode:$("mode").value,proxy:$("proxy").value.trim()};
}
function resetTest(){
  testing++;
  $("probeResult").textContent="IMAP　未测试\nSMTP　未测试";
  $("configError").textContent="";
  $("probe").disabled=false;
  $("endpoint").hidden=$("mode").value==="direct";
  if($("endpoint").hidden)$("proxy").value="";
}
function dirtyConfig(){
  return $("mode").value!==edited.route||$("proxy").value.trim()!==edited.proxy||!!$("secret").value;
}
async function leaveSettings(){
  if(!dirtyConfig()||await ask("放弃连接设置的改动？","已保存的配置保持不变。"))$("config").close();
}
function cancelSettings(event){event.preventDefault();leaveSettings()}
$("config").oncancel=cancelSettings;
function selectAccount(){
  edited=info($("which").value);
  $("last").textContent=edited.last_refresh===null?"尚未同步":"最近同步 "+fmt(edited.last_refresh);
  $("mode").value=edited.route;
  $("proxy").value=edited.proxy;
  $("secret").value="";
  $("renew").hidden=!providerDomain(edited.address);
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
$("mode").onchange=$("secret").oninput=$("proxy").oninput=resetTest;
$("dismiss").onclick=leaveSettings;
$("config").onclose=()=>{testing++;$("secret").value=""};
$("probe").onclick=async()=>{
  const seq=++testing,candidate=connection();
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
  const cfg=connection();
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

function showActions(m,el,reset=true){
  if(reset){
    $("files").replaceChildren();
    $("reply").disabled=$("forward").disabled=true;
  }
  $("actionError").textContent="";
  $("tools").hidden=false;
  $("seen").textContent=m.seen?"标为未读":"标为已读";
  $("starred").textContent=m.starred?"取消星标":"加星";
  for(const kind of ["reply","forward"])$(kind).onclick=()=>launch(m.account_id,kind,m.id);
  for(const action of ["seen","starred","trash"]){
    $(action).disabled=false;
    $(action).onclick=async()=>{
      if(action==="trash"&&!await ask("移至废纸篓？",m.subject||"无主题"))return;
      if(current!==el)return;
      const controls=["seen","starred","trash"];
      controls.forEach(k=>$(k).disabled=true);
      $("actionError").textContent="";
      try{
        const result=await invoke("change_message",{...versioned(m.account_id),message:m.id,action,value:!m[action]});
        if(el.isConnected){
          if(action==="trash"){
            const adjacent=el.nextElementSibling||el.previousElementSibling;
            el.remove();
            if(current===el){if(adjacent)adjacent.click();else await list()}
          }else{
            [m.seen,m.starred]=result;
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
      }catch(e){if(current===el)$("actionError").textContent=why(e)+" 请刷新核对后重试。"}
      finally{if(current===el)controls.forEach(k=>$(k).disabled=false)}
    };
  }
}
function showFiles(m,files){
  $("reply").disabled=$("forward").disabled=false;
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
    await invoke("compose",{start:{...versioned(id),kind,message,revision,dark:document.documentElement.dataset.theme==="dark"}});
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
    }
    if(!entries.length)$("entries").textContent="暂无草稿和发送记录";
  }catch(e){$("entries").textContent=why(e)}
}
$("drafts").onclick=()=>{$("library").showModal();library()};
window.draftsChanged=()=>{if($("library").open)library()};
$("search").oncompositionstart=()=>{composing=true;clearTimeout(timer)};
$("search").oncompositionend=()=>{composing=false;clearTimeout(timer);timer=setTimeout(()=>list(),180)};
document.addEventListener("keydown",e=>{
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
