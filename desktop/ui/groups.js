"use strict";
let group=null;
const collection=$("collection");
function closeCollection(){
  if(!group)return;
  group=null;
  document.querySelector("main").append(article);
  article.hidden=true;
  collection.replaceChildren();
  collection.hidden=true;
}
function senderName(m){
  return m.sender.replace(/\s*<[^<>]+@[^<>]+>$/, "").trim()||m.address||m.sender||"未知发件人";
}
function openCollection(m,el,target=null){
  removeReadRow();
  showEmpty("","");
  const state=group={m,el};
  current=el;
  for(const old of $("rows").querySelectorAll("[aria-current]"))old.removeAttribute("aria-current");
  el.setAttribute("aria-current","true");
  document.body.classList.add("reading");
  collection.hidden=false;$("empty").hidden=true;
  const heading=node("div","groupTitle","");
  heading.append(node("h2","crop",senderName(m)+" 的所有邮件"),node("span","crop",address(m.account_id)));
  heading.title=m.address+" · "+$("scope").textContent;
  const more=command("加载更多",()=>load());
  collection.append(heading,more);
  collection.scrollTop=0;
  let before=null,inserted=null;
  async function load(){
    more.disabled=true;
    try{
      const page=await queryPage({member:m.address,account:m.account_id,before});
      if(group!==state)return;
      if(inserted)page.items=page.items.filter(item=>item.id!==inserted);
      if(target&&!page.items.some(item=>item.id===target.id)){
        inserted=target.id;
        page.items.unshift(target);
      }
      const cards=page.items.map(item=>{
        const card=node("div","card",""),button=row(item);
        button.classList.add("summary");
        button.setAttribute("aria-expanded","false");
        button.querySelector(".date").textContent=fmt(item.timestamp_s);
        button.querySelector(".headline").textContent=item.subject||"无主题";
        button.append(button.querySelector(".date"),node("span","flag"+(item.starred?" raised":""),item.starred?"⚑":"⚐"));
        button.onclick=()=>{
          const closing=current===button;
          reading++;
          current?.removeAttribute("aria-current");
          if(current!==state.el)current?.setAttribute("aria-expanded","false");
          article.hidden=true;$("tools").hidden=true;
          current=state.el;state.el.setAttribute("aria-current","true");
          if(closing)return;
          card.append(article);
          button.setAttribute("aria-expanded","true");
          openBody(item,button);
          state.el.setAttribute("aria-current","true");
        };
        card.append(button);
        more.before(card);
        return button;
      });
      loadSnippets(cards);
      if(target){
        const selected=cards.find(button=>button.dataset.mid===target.id);
        target=null;
        selected?.click();
        selected?.scrollIntoView({block:"nearest"});
      }
      before=page.next;more.hidden=!before;
      if(!cards.length&&!collection.querySelector(".card"))await list();
    }catch(e){more.textContent=why(e)+" 重试"}
    finally{more.disabled=false}
  }
  load();
}
function updateCounts(m,previous){
  const delta=Number(previous)-Number(m.seen);
  if(!delta)return;
  setUnread(Math.max(0,parseInt($("count").textContent)+delta));
  if(group&&group.m.account_id===m.account_id&&group.m.address===m.address){
    group.m.unread=Math.max(0,group.m.unread+delta);
    group.m.seen=!group.m.unread;
    group.el.classList.toggle("unread",!group.m.seen);
    if(view==="unread"||filter==="unread")refreshUnreadGroup(group);
  }
}
// Keep the expanded message readable, but replace its list entry with
// the newest remaining match as soon as the server confirms the read.
async function refreshUnreadGroup(state){
  const seq=state.refresh=(state.refresh||0)+1;
  try{
    const page=await queryPage({account:state.m.account_id,member:state.m.address});
    if(state!==group||state.refresh!==seq)return;
    const newest=page.items[0];
    if(!newest){state.el.remove();return}
    const m={...newest,count:page.unread,unread:page.unread};
    const updated=row(m);
    updated.setAttribute("aria-current","true");
    state.el.replaceWith(updated);
    if(current===state.el)current=updated;
    state.el=updated;state.m=m;
    loadSnippets([updated]);
    for(const other of $("rows").children){
      if(other===updated)continue;
      const o=rowData.get(other);
      if(o.timestamp_s<m.timestamp_s||o.timestamp_s===m.timestamp_s&&BigInt(o.id)<BigInt(m.id)){
        other.before(updated);return;
      }
    }
    $("rows").append(updated);
  }catch(e){$("notice").textContent=why(e)}
}
async function changeRule(id,addr,mode){
  try{
    const rules=await invoke("sender_rules",{change:[id,info(id).version,addr,mode]});
    if($("groupDialog").open)drawRules(rules);
    $("suggest").hidden=true;
    if(mode==="on"||mode==="later"||mode==="reset")await list();
  }catch(e){$("notice").textContent=why(e)}
}
function drawRules(rules){
  const root=$("groupItems");
  root.replaceChildren();
  if(!rules.length)root.append(node("p","","暂无规则。右键单封邮件可开启聚合。"));
  for(const r of rules){
    const line=node("div","preference","");
    const label=node("div","crop",r.address);
    label.title=r.address;
    label.append(node("small","crop",address(r.account)+" · "+({on:"聚合中",later:"暂停推荐 7 天",never:"不再提醒"})[r.mode]));
    line.append(label);
    if(r.mode!=="on")line.append(command("开启聚合",()=>changeRule(r.account,r.address,"on")));
    line.append(command(r.mode==="on"?"取消聚合":"恢复推荐",()=>changeRule(r.account,r.address,r.mode==="on"?"later":"reset")));
    root.append(line);
  }
}
$("groupSettings").onclick=async()=>{
  try{drawRules(await invoke("sender_rules"));$("groupDialog").showModal()}
  catch(e){$("notice").textContent=why(e)}
};
$("groupDialog").querySelector("button").onclick=()=>$("groupDialog").close();
async function recommend(seq){
  if(view!=="physical"||folder!=="INBOX"||filter!=="all"||$("search").value||selecting)return;
  try{
    const c=await invoke("suggestion",{account});
    if(!c||seq!==generation||selecting)return;
    const prompt=$("suggest");
    prompt.title=address(c.account)+" · "+c.address;
    prompt.replaceChildren(node("p","","最近 30 天收到了 "+c.count+" 封来自 "+senderName(c)+" 的邮件，是否聚合显示？"));
    for(const [mode,title] of [["on","开启聚合"],["later","暂不"],["never","不再提醒"]]){
      prompt.append(command(title,()=>changeRule(c.account,c.address,mode)));
    }
    prompt.hidden=false;
  }catch(e){if(seq===generation)$("notice").textContent=why(e)}
}
function rowMenu(e,m,el){
  e.preventDefault();
  if(selecting||busy)return;
  const menu=$("rowMenu");
  menu.hidePopover();menu.replaceChildren();
  const add=(name,fn)=>menu.append(command(name,()=>{menu.hidePopover();if(el.isConnected)fn()}));
  if(m.count===1)for(const action of ["seen","starred"]){
    const label=action==="starred"?flagLabel(m):m.seen?"标为未读":"标为已读";
    add(label,async()=>{
      if(pendingSeen.has(m.id))return;
      manualThrough=reading;
      try{
        await changeMessage(versioned(m.account_id),m.id,action,!m[action]);
        accounts=await invoke("inboxes");renderAccounts();await list();
      }catch(err){$("notice").textContent=why(err)}
    });
  }
  if(m.address)add(m.grouped?"取消聚合":"按发件人聚合",()=>changeRule(m.account_id,m.address,m.grouped?"later":"on"));
  if(m.count>1)add("展开 "+m.count+" 封邮件",()=>openCollection(m,el));
  if(!menu.childElementCount)return;
  menu.showPopover();
  const rect=el.getBoundingClientRect();
  menu.style.left=Math.max(0,Math.min(e.clientX||rect.x+40,innerWidth-menu.offsetWidth))+"px";
  menu.style.top=Math.max(0,Math.min(e.clientY||rect.y,innerHeight-menu.offsetHeight))+"px";
  menu.firstChild.focus();
}
$("readAll").onclick=async()=>{
  if(busy||selecting||batchRunning)return;
  const seq=generation,batches=new Map();
  let total=0,done=0;
  batchRunning=true;
  $("readAll").disabled=true;
  try{
    const targets=await invoke("unread_targets",{query:viewQuery({flat:true})});
    if(seq!==generation)return;
    for(const [id,name,mid] of targets){
      const key=JSON.stringify([id,name]);
      if(!batches.has(key))batches.set(key,{target:versioned(id),ids:[]});
      batches.get(key).ids.push(mid);total++;
    }
    if(!total||!await ask("将 "+total+" 封邮件全部标为已读？",
      (address(account)||"所有账号")+" · "+$("scope").textContent+" · 当前本地筛选和搜索结果（含所有分页）\n将同步修改服务器标记。")||seq!==generation)return;
    let stop=false;
    const dlg=$("batchProgress");
    $("stopBatch").hidden=$("stopBatch").disabled=false;
    $("stopBatch").onclick=()=>{stop=true};
    dlg.oncancel=e=>{e.preventDefault();stop=true};dlg.showModal();
    try{
      for(const {target,ids} of batches.values()){
        for(let i=0;i<ids.length&&!stop;i+=50){
          $("batchStatus").textContent="全标已读 · "+done+" / "+total;
          const result=await invoke("batch_flags",{...target,messages:ids.slice(i,i+50),action:"seen",value:true});
          done+=result.filter(([,seen])=>seen).length;
        }
      }
      $("notice").textContent="已确认 "+done+" / "+total+" 封已读。";
    }finally{
      dlg.close();accounts=await invoke("inboxes");renderAccounts();await list();
    }
  }catch(e){$("notice").textContent="已确认 "+done+" / "+total+" 封。"+why(e)+" 请刷新核对。"}
  finally{batchRunning=false;$("readAll").disabled=!parseInt($("count").textContent)}
};
