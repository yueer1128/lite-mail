"use strict";
const arrivals=new Set();
function scheduleOptions(id){
  try{
    const v=JSON.parse(localStorage.getItem("auto."+id));
    if(v&&[0,5,15,30,60].includes(v.minutes))
      return {minutes:v.minutes,startup:v.startup===true,notify:v.notify===true};
  }catch{}
  return {minutes:0,startup:false,notify:false};
}
async function restoreSchedule(id,launch){
  const options=scheduleOptions(id);
  if(!options.minutes&&!(launch&&options.startup))return;
  try{await invoke("schedule",{account:id,...options,startup:launch&&options.startup})}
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
  $("startup").checked=prefs.startup;
  $("attention").checked=prefs.notify;
  $("autoError").textContent="";
}
$("automatic").onclick=()=>{
  $("autoAccount").replaceChildren(...accounts.map(a=>new Option(a.address,a.account_id)));
  $("autoAccount").value=account||accounts[0].account_id;
  selectSchedule();
  $("schedule").showModal();
};
$("autoAccount").onchange=selectSchedule;
$("autoCancel").onclick=()=>$("schedule").close();
$("schedule").oncancel=e=>{if($("autoSave").disabled)e.preventDefault()};
$("autoSave").onclick=async()=>{
  const id=$("autoAccount").value;
  const prefs={minutes:Number($("interval").value),startup:$("startup").checked,notify:$("attention").checked};
  const controls=$("schedule").querySelectorAll("button,input,select");
  controls.forEach(el=>el.disabled=true);
  try{
    await invoke("schedule",{account:id,...prefs,startup:false});
    localStorage.setItem("auto."+id,JSON.stringify(prefs));
    $("schedule").close();
    $("notice").textContent=prefs.minutes?"已设置每 "+prefs.minutes+" 分钟检查一次。":
      prefs.startup?"定时检查已关闭，下次启动时检查一次。":"已关闭该账号的自动收信。";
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
