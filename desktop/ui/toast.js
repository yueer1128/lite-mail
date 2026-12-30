"use strict";
const invoke=window.__TAURI__.core.invoke;
const $=id=>document.getElementById(id);
const card=$("toast"), summary=$("summary"), items=$("items");
const action=args=>invoke("toast_action",args);
let remaining=0,started=0,timer,closed=false,ready=false;
function closeCard(message){
  if(closed)return;
  closed=true;
  clearTimeout(timer);
  action({message}).catch(()=>action({}));
}
function resume(){
  if(closed||!ready||timer||card.matches(":hover"))return;
  started=performance.now();
  timer=setTimeout(()=>{
    card.classList.remove("visible");
    timer=setTimeout(()=>closeCard(),180);
  },remaining);
}
card.onmouseenter=()=>{
  if(!timer||!card.classList.contains("visible"))return;
  clearTimeout(timer);
  timer=null;
  remaining=Math.max(0,remaining-(performance.now()-started));
};
card.onmouseleave=resume;
$("dismiss").onclick=()=>closeCard();
card.onclick=e=>{
  if(!e.target.closest("button,#items"))summary.click();
};
function name(m){
  return m.sender.replace(/\s*<[^<>]+@[^<>]+>$/,"").trim()||m.sender||"未知发件人";
}
function resize(){
  const height=Math.ceil(document.body.getBoundingClientRect().height);
  return action({height});
}
async function show(){
  const batch=await invoke("toast_data");
  const [m]=batch, many=batch.length>1;
  remaining=many?7000:5000;
  $("initial").textContent=many?(batch.length>99?"99+":batch.length):Array.from(name(m))[0].toUpperCase();
  $("sender").textContent=many?batch.length+" 封新邮件":name(m);
  $("headline").hidden=many;
  $("headline").textContent=m.subject||"无主题";
  $("arrow").hidden=!many;
  if(many){
    const accounts=new Set(batch.map(x=>x.account));
    const names=[...new Set(batch.map(name))];
    $("preview").textContent="来自 "+accounts.size+" 个账号："+names.slice(0,2).join("、")+(names.length>2?" 等":"");
    summary.setAttribute("aria-expanded","false");
    summary.onclick=async()=>{
      if(!items.childElementCount)for(const mail of batch){
        const el=document.createElement("button"),sender=document.createElement("strong");
        sender.textContent=name(mail);
        el.append(sender,mail.subject||"无主题");
        el.onclick=()=>closeCard(mail.id);
        items.append(el);
      }
      items.hidden=!items.hidden;
      summary.setAttribute("aria-expanded",String(!items.hidden));
      await resize();
    };
  }else{
    $("preview").textContent=m.preview||"点击查看邮件正文";
    summary.onclick=()=>closeCard(m.id);
  }
  await resize();
  requestAnimationFrame(()=>requestAnimationFrame(()=>{
    card.classList.add("visible");
    ready=true;
    resume();
  }));
}
show().catch(()=>closeCard());
