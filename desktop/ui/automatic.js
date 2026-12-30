"use strict";
const arrivals=new Set();
function scheduleOptions(id){
  try{
    const v=JSON.parse(localStorage.getItem("auto."+id));
    if(v&&[0,5,15,30,60].includes(v.minutes))
      return {minutes:v.minutes,idle:v.minutes>0&&v.idle===true,startup:v.startup===true,notify:v.notify===true,seen:v.seen!==false};
  }catch{}
  return {minutes:0,startup:false,notify:false,seen:true};
}
async function restoreSchedule(id,launch){
  const options=scheduleOptions(id);
  if(!options.minutes&&!(launch&&options.startup))return;
  try{await invoke("schedule",{account:id,minutes:options.minutes,idle:!!options.idle,notify:options.notify,startup:launch&&options.startup})}
  catch(e){syncErrors.set(id,why(e));renderAccounts()}
}
function forgetSchedule(id){
  try{localStorage.removeItem("auto."+id)}catch{}
  arrivals.delete(id);
  $("arrivals").hidden=!arrivals.size;
}
function startSchedules(){
  for(const a of accounts)restoreSchedule(a.account_id,true);
}
if(document.body.dataset.ready)startSchedules();
else window.addEventListener("inboxready",startSchedules,{once:true});

function selectSchedule(){
  const prefs=scheduleOptions($("autoAccount").value);
  $("interval").value=String(prefs.minutes);
  $("idle").checked=!!prefs.idle;
  $("startup").checked=prefs.startup;
  $("attention").checked=prefs.notify;
  $("autoSeen").checked=prefs.seen;
  $("autoError").textContent="";
}
$("automatic").onclick=()=>{
  $("autoAccount").replaceChildren(...accounts.map(a=>new Option(a.address,a.account_id)));
  $("autoAccount").value=account||accounts[0].account_id;
  selectSchedule();
  $("schedule").showModal();
};
$("autoAccount").onchange=selectSchedule;
$("idle").onchange=()=>{if($("idle").checked&&$("interval").value==="0")$("interval").value="5"};
$("interval").onchange=()=>{if($("interval").value==="0")$("idle").checked=false};
$("autoCancel").onclick=()=>$("schedule").close();
$("schedule").oncancel=e=>{if($("autoSave").disabled)e.preventDefault()};
$("autoSave").onclick=async()=>{
  const id=$("autoAccount").value;
  const prefs={minutes:Number($("interval").value),idle:$("idle").checked&&$("interval").value!=="0",startup:$("startup").checked,notify:$("attention").checked,seen:$("autoSeen").checked};
  const controls=$("schedule").querySelectorAll("button,input,select");
  controls.forEach(el=>el.disabled=true);
  try{
    const previous=scheduleOptions(id);
    if(previous.seen===prefs.seen||previous.minutes!==prefs.minutes||previous.notify!==prefs.notify||!!previous.idle!==prefs.idle)
      await invoke("schedule",{account:id,minutes:prefs.minutes,idle:prefs.idle,notify:prefs.notify,startup:false});
    localStorage.setItem("auto."+id,JSON.stringify(prefs));
    $("schedule").close();
    $("notice").textContent=address(id)+" · "+(prefs.idle?"已启用实时收信。":prefs.minutes?"每 "+prefs.minutes+" 分钟检查一次。":
      prefs.startup?"下次启动时检查一次。":"仅手动收信。")+(prefs.seen?"打开邮件后自动标为已读。":"手动标记已读。");
  }catch(e){$("autoError").textContent=why(e)}
  finally{controls.forEach(el=>el.disabled=false)}
};
window.mailUpdate=async(id,count,status)=>{
  if(!info(id))return;
  if(status!=="OK"){
    if(status==="ROUTE_BLOCKED")return;
    const retry=["TIMEOUT","OFFLINE","PROXY_UNAVAILABLE"].includes(status);
    syncErrors.set(id,retry?"自动收信失败，请检查连接。":"自动收信已暂停，请检查账号并重新保存自动收信设置。");
    renderAccounts();
    return;
  }
  syncErrors.delete(id);
  try{
    const fresh=await invoke("inboxes");
    if(!info(id)||!fresh.some(a=>a.account_id===id))return;
    accounts=fresh;
    renderAccounts();
    if(account===id)loadFolders();
    if(count){
      arrivals.add(id);
      $("arrivals").textContent="有新邮件 · 查看收件箱";
      $("arrivals").hidden=false;
    }
    // Never dismiss a message, clear a search, or jump a scrolled list.
    if(!busy&&!selecting&&!current&&folder==="INBOX"&&(!account||account===id)&&
       !$("search").value&&!$("scroll").scrollTop&&$("rows").childElementCount<=50)await list();
  }catch(e){$("notice").textContent=why(e)}
};
$("arrivals").onclick=()=>{
  const target=arrivals.size===1?[...arrivals][0]:null;
  arrivals.clear();
  $("arrivals").hidden=true;
  choose(target);
};
