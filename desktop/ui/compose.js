"use strict";
const $=id=>document.getElementById(id);
const invoke=window.__TAURI__.core.invoke;
const inputs=["to","cc","bcc","subject","text"];
let seq=0,stored=0,timer,saved=false,locked=false,busy=false,ime=false,loaded=false;
let queue=Promise.resolve();
function controls(){
  const blocked=!loaded||busy||locked;
  for(const id of [...inputs,"send","save","attach","switch","book","signature"])$(id).disabled=blocked;
  for(const button of $("attachments").children)button.disabled=blocked;
  $("discard").disabled=busy||!loaded||(!saved&&locked);
  $("close").disabled=busy;
}
function status(text,error=false){
  $("status").textContent=text;
  $("status").classList.toggle("error",error);
}
function ask(title,note){
  $("title").textContent=title;
  $("description").textContent=note;
  $("decision").returnValue="";
  $("no").onclick=()=>$("decision").close("no");
  $("yes").onclick=()=>$("decision").close("yes");
  return new Promise(resolve=>{
    $("decision").onclose=()=>resolve($("decision").returnValue==="yes");
    $("decision").showModal();
  });
}
function snapshot(){
  const addresses=id=>$(id).value.split(/[,;，；\n]/).map(s=>s.trim()).filter(Boolean);
  return {to:addresses("to"),cc:addresses("cc"),bcc:addresses("bcc"),subject:$("subject").value,text:$("text").value};
}
function tooLarge(text,limit){
  // Avoid allocating an encoded copy of a multi-megabyte draft.
  if(text.length>limit)return true;
  if(text.length*3<=limit)return false;
  let bytes=0;
  for(const char of text){
    const cp=char.codePointAt(0);
    bytes+=cp<128?1:cp<2048?2:cp<65536?3:4;
    if(bytes>limit)return true;
  }
  return false;
}
function flush(force=false){
  clearTimeout(timer);
  const target=seq, fields=snapshot();
  const work=queue.then(async()=>{
    if(!force&&stored>=target)return;
    if(tooLarge(fields.text,2097152))throw Error("正文超过 2 MiB，请缩短后重试。");
    if(tooLarge(fields.subject,8192))throw Error("主题超过 8 KiB，请缩短后重试。");
    status("正在保存…");
    await invoke("save_editor",{fields});
    saved=true;
    stored=target;
    if(stored===seq)status("已保存 "+new Date().toLocaleTimeString("zh-CN"));
  });
  queue=work.catch(e=>status(e.message||"保存失败，请重试。",true));
  return work;
}
function changed(){
  if(locked)return;
  seq++;
  status("有未保存的改动");
  clearTimeout(timer);
  if(!ime)timer=setTimeout(()=>flush(),1000);
}
function files(list){
  $("attachments").replaceChildren();
  list.forEach(([name,size],remove)=>{
    const b=document.createElement("button");
    b.textContent=name+" · "+Math.ceil(size/1024)+" KB　×";
    b.title="移除 "+name;
    b.onclick=()=>editFile(remove);
    $("attachments").append(b);
  });
}
async function editFile(remove){
  if(busy||locked)return;
  busy=true;controls();
  try{
    await queue;
    files(await invoke("edit_file",{remove}));
    changed();
  }catch(e){if(e.code!=="CANCELLED")status(e.message||"附件处理失败",true)}
  finally{busy=false;controls()}
}
window.requestClose=async(exit=false,discard=false)=>{
  if(busy||$("decision").open)return;
  busy=true;controls();clearTimeout(timer);
  try{
    if(discard){
      if(!await ask("丢弃草稿？","已保存的本地草稿和当前编辑内容将一并删除。")){
        if(stored!==seq&&!locked)timer=setTimeout(()=>flush(),1000);
        return;
      }
      await queue;
    }else if(loaded&&!locked)await flush();
    await invoke("close_editor",{exit,discard});
  }catch(e){status((e.message||"操作失败")+" 请重试或明确丢弃。",true)}
  finally{busy=false;controls()}
};
async function send(){
  if(!loaded||busy||locked||ime)return;
  const fields=snapshot(),addresses=[...fields.to,...fields.cc,...fields.bcc];
  if(!addresses.length){status("请填写收件人。",true);return}
  busy=true;controls();
  try{
    if(!await ask("确认发送？","发件人 "+$("from").textContent+"\n收件地址（含抄送、密送）\n"+addresses.join("\n")+"\n\n主题 "+(fields.subject||"无主题")))return;
    await flush(!saved);
    status("正在提交，请勿重复发送…");
    const report=await invoke("submit_editor");
    locked=report.state!=="failed";
    if(report.state==="accepted")saved=false;
    const label={accepted:"邮件已提交",unknown:"可能已发送，请先检查已发送文件夹",sending:"提交中，请稍后查看记录",failed:"发送失败，请修改后重新提交"};
    status(label[report.state],report.state!=="accepted");
    $("result").textContent=[report.detail,report.error].filter(Boolean).join("\n");
    if(!locked)changedAfterFailure();
  }catch(e){
    if(e.code==="SEND_UNKNOWN")locked=true;
    status(e.message||"请检查发送记录后再操作。",true);
  }finally{busy=false;controls()}
}
function changedAfterFailure(){
  // Require a new saved revision before retry, never issue a second automatic submission.
  $("result").textContent+="\n如需重试，请修改内容或重新存草稿。";
}
$("attach").onclick=()=>editFile(null);
$("extra").onclick=()=>{$("copy").hidden=!$("copy").hidden};
$("save").onclick=()=>flush(true);
$("discard").onclick=()=>window.requestClose(false,true);
$("close").onclick=()=>window.requestClose();
$("send").onclick=send;
for(const id of inputs)$(id).oninput=changed;
document.addEventListener("compositionstart",()=>{ime=true;clearTimeout(timer)});
document.addEventListener("compositionend",()=>{ime=false;changed()});
document.addEventListener("keydown",e=>{
  if(document.querySelector("dialog[open]"))return;
  if(ime||e.isComposing||e.keyCode===229||!e.ctrlKey||busy||locked||!loaded)return;
  if(e.key.toLowerCase()==="s"){e.preventDefault();flush(true)}
  if(e.key==="Enter"){e.preventDefault();send()}
});
controls();
(async()=>{
  try{
    const data=await invoke("editor_data");
    identities(data);
    for(const id of inputs)$(id).value=Array.isArray(data[id])?data[id].join(", "):data[id];
    $("copy").hidden=!(data.cc.length||data.bcc.length);
    saved=data.saved;
    locked=data.locked;
    files(data.files);
    loaded=true;controls();
    if(locked)status("请核对发送记录和已发送文件夹，禁止重复提交。",true);
    else if(!saved&&(data.text||data.subject||data.to.length))changed();
    else status(saved?"已保存":"纯文本邮件");
    $(data.to.length?"text":"to").focus();
    document.body.dataset.ready="true";
  }catch(e){status(e.message||"读取草稿失败",true)}
})();

function identities(data){
  signature=data.signature;
  contacts=data.contacts;
  $("suggestions").replaceChildren();
  $("from").textContent=data.address;
  const el=$("switch");
  el.hidden=!data.identities.length;
  el.replaceChildren(new Option("切换发件邮箱",""));
  for(const [id,version,addr] of data.identities){
    const option=new Option(addr,id);
    option.dataset.version=version;
    el.append(option);
  }
}
let contacts=[],signature="";
$("signature").onclick=()=>{
  $("signatureOwner").textContent=$("from").textContent;
  $("signatureText").value=signature;
  $("signatureInfo").textContent="留空保存可清除签名。插入位置为正文光标处。";
  $("signatureBox").showModal();
};
$("signatureCancel").onclick=()=>$("signatureBox").close();
async function saveSignature(insert){
  const text=$("signatureText").value;
  if(tooLarge(text,8192)){$("signatureInfo").textContent="签名最多 8 KiB。";return}
  const box=$("signatureBox");
  if(box.dataset.pending)return;
  box.dataset.pending="1";
  box.oncancel=e=>e.preventDefault();
  $("signatureCancel").disabled=true;
  try{
    signature=await invoke("save_signature",{text});
    box.close();
    if(insert&&signature){
      const body=$("text"),pos=body.selectionStart;
      const block=(pos?"\n\n":"")+"-- \n"+signature+"\n";
      body.setRangeText(block,pos,pos,"end");
      body.focus();changed();
    }
  }catch(e){$("signatureInfo").textContent=e.message||"保存失败。"}
  finally{delete box.dataset.pending;box.oncancel=null;$("signatureCancel").disabled=false}
}
$("signatureSave").onclick=()=>saveSignature(false);
$("signatureInsert").onclick=()=>saveSignature(true);
for(const id of ["to","cc","bcc"]){
  const field=$(id);
  field.setAttribute("list","suggestions");
  const suggest=()=>{
    const value=field.value;
    const tail=value.split(/[,;，；]/).pop();
    const prefix=value.slice(0,value.length-tail.length);
    const key=tail.trim().toLowerCase();
    const matches=contacts.filter(([email,name])=>(email+" "+name).toLowerCase().includes(key)).slice(0,20);
    $("suggestions").replaceChildren(...matches.map(([email,name])=>new Option(name,prefix+(prefix?" ":"")+email)));
  };
  field.addEventListener("focus",suggest);
  field.addEventListener("input",suggest);
}
function showContacts(index=0){
  $("people").replaceChildren(new Option("新建联系人",""),...contacts.map(([email,name])=>new Option(name?name+" · "+email:email,email)));
  $("people").selectedIndex=index;
  $("people").onchange();
}
$("people").onchange=()=>{
  const person=contacts[$("people").selectedIndex-1];
  [$("contactEmail").value,$("contactName").value]=person||["",""];
  $("contactEmail").readOnly=!!person;
  $("contactRemove").disabled=$("contactUse").disabled=!person;
  $("bookResult").textContent="";
};
$("book").onclick=()=>{
  $("bookOwner").textContent=$("from").textContent;
  showContacts();
  $("contacts").showModal();
};
$("bookClose").onclick=()=>$("contacts").close();
$("contactUse").onclick=()=>{
  const list=snapshot().to,email=$("people").value;
  if(!list.some(a=>a.toLowerCase()===email.toLowerCase()))list.push(email);
  $("to").value=list.join(", ");
  $("contacts").close();
  changed();
};
async function editContact(remove){
  const email=$("contactEmail").value.trim();
  if(remove&&!await ask("删除联系人？",email))return;
  try{
    contacts=await invoke("update_contact",{email,name:remove?null:$("contactName").value.trim()});
    showContacts(1+contacts.findIndex(([a])=>a.toLowerCase()===email.toLowerCase()));
    $("bookResult").textContent=remove?"已删除":"已保存";
  }catch(e){$("bookResult").textContent=e.message||"请检查邮箱地址。"}
}
$("contactRemove").onclick=()=>editContact(true);
$("contactSave").onclick=()=>editContact(false);
$("switch").onchange=async()=>{
  const opt=$("switch").selectedOptions[0];
  if(!opt.value||busy||locked)return;
  busy=true;controls();
  try{
    await flush();
    if(!await ask("切换发件邮箱？","当前内容和附件将随草稿移到 "+opt.text))return;
    const updated=await invoke("switch_sender",{account:opt.value,version:opt.dataset.version});
    identities(updated);
    status("发件邮箱已切换");
  }catch(e){status(e.message||"无法切换发件邮箱",true)}
  finally{$("switch").selectedIndex=0;busy=false;controls()}
};
