"use strict";
const labelsByRole={inbox:"收件箱",unread:"未读邮件",flagged:"红旗邮件",drafts:"草稿箱",sent:"已发送",junk:"垃圾邮件",trash:"已删除",archive:"归档",all:"所有邮件"};
const quickNames={inbox:"所有收件箱",unread:"所有未读",flagged:"所有红旗",drafts:"所有草稿箱",sent:"所有已发送"};
let view="physical",directory=[],directorySeq=0,directorySource=null;
let treePrefs={};
try{treePrefs=JSON.parse(localStorage.getItem("folderTree"))||{}}catch{}
const order=treePrefs.order||Object.keys(quickNames);
treePrefs.order=order;
function persistTree(){
  try{localStorage.setItem("folderTree",JSON.stringify(treePrefs))}
  catch{$("notice").textContent="无法保存文件夹偏好。"}
}
async function refreshDirectory(){
  directorySource=accounts;
  const seq=++directorySeq;
  try{
    const data=await invoke("directory");
    if(seq!==directorySeq)return;
    directory=data;drawTree();
  }catch(e){directorySource=null;$("notice").textContent=why(e)}
}
function command(label,fn){
  const button=node("button","",label);
  button.onclick=fn;return button;
}
function provider(email){
  const domain=email.split("@").pop().toLowerCase();
  const kind=({"gmail.com":"G","googlemail.com":"G","qq.com":"QQ","foxmail.com":"F","163.com":"163","126.com":"126","yeah.net":"Y","outlook.com":"O","hotmail.com":"O"})[domain];
  return kind?node("span","provider p"+kind,kind):icon("mail");
}
function branch(root,key,label,glyph,count,active,onSelect,children,tip=label){
  const line=node("div","branch",""),btn=command("",onSelect);
  const isOpen=!!treePrefs[key];
  if(children){
    const toggle=command("",()=>{treePrefs[key]=!isOpen;persistTree();drawTree()});
    toggle.className="toggle";toggle.append(icon("arrow"));
    toggle.setAttribute("aria-expanded",String(isOpen));
    toggle.setAttribute("aria-label",(isOpen?"折叠":"展开")+label);
    line.append(toggle);
  }
  btn.append(glyph,node("span","crop",label));
  if(count)btn.append(node("b","",count));
  btn.title=tip;
  btn.setAttribute("aria-pressed",String(active));
  line.append(btn);root.append(line);
  if(children&&isOpen)children();
  return btn;
}
function entries(id){
  const rows=directory.filter(r=>r.account===id);
  for(const role of ["inbox","unread","flagged"]){
    if(!rows.some(r=>r.role===role&&(role==="inbox"||!r.name)))
      rows.push({account:id,name:role==="inbox"?"INBOX":"",role,unread:0});
  }
  return rows;
}
function drawTree(){
  const quick=$("quick"),root=$("accounts");
  quick.replaceChildren();root.replaceChildren();
  const selected=directory.find(f=>f.account===account&&f.name===folder);
  const role=view==="physical"?folder==="INBOX"?"inbox":selected?.role:view;
  const title=account?labelsByRole[role]||folderLabel(folder):quickNames[role];
  $("scope").textContent=title;$("scope").title=[address(account),title].filter(Boolean).join(" · ");
  $("manageFolders").disabled=view!=="physical";
  $("refresh").title=["unread","flagged"].includes(view)?"联网刷新各收件箱，其他文件夹使用本地缓存":"联网刷新当前文件夹";
  for(const key of order){
    if(treePrefs["hide"+key])continue;
    const available=accounts.map(a=>({a,rows:entries(a.account_id).filter(r=>r.role===key&&(key!=="flagged"||!r.name))})).filter(t=>t.rows.length);
    const sum=rows=>rows.reduce((n,f)=>n+f.unread,0);
    const go=id=>choose(id,"INBOX",key==="inbox"?"physical":key);
    const btn=branch(quick,key,quickNames[key],icon(key),sum(available.flatMap(t=>t.rows)),!account&&role===key,()=>go(null),()=>{
      for(const {a,rows} of available){
        const id=a.account_id;
        branch(quick,null,a.address,provider(a.address),sum(rows),account===id&&role===key,()=>go(id));
      }
    });
    if(key==="inbox")btn.id="all";
  }
  for(const a of accounts){
    const id=a.account_id,failure=syncErrors.get(id);
    const route=({direct:"直连",system:"Windows 系统代理",socks5:"SOCKS5",http_connect:"HTTP 代理"})[a.route]||a.route;
    const last=a.last_refresh===null?"尚未同步":"上次同步 "+fmt(a.last_refresh);
    const status=syncing.has(id)?"正在同步…":failure||last;
    const tip=[a.address,route,a.pending_flags?a.pending_flags+" 项标记待同步":"",status].filter(Boolean).join(" · ");
    const btn=branch(root,"a"+id,a.address,provider(a.address),a.unread,account===id&&!treePrefs["a"+id],()=>choose(id),()=>{
      const rank=f=>Object.keys(labelsByRole).indexOf(f.role)+1||100;
      const rows=entries(id).sort((x,y)=>rank(x)-rank(y));
      for(const f of rows){
        if(f.role==="flagged"&&f.name)continue;
        const kind=f.name?"physical":f.role;
        const name=f.name||"INBOX";
        const label=rows.filter(x=>x.role===f.role).length>1&&f.name?folderLabel(name):labelsByRole[f.role]||folderLabel(name);
        branch(root,null,label,icon(paths[f.role]?f.role:"folder"),f.unread,
          account===id&&view===kind&&folder===name,()=>choose(id,name,kind),null,folderLabel(f.name)||label);
      }
    },tip);
    btn.className="account";
    const state=node("span","sync"+(failure?" failed":""),failure?"!":syncing.has(id)?"↻":a.pending_flags?"•":"");
    state.title=tip;btn.append(state);
  }
}
$("editQuick").onclick=()=>{
  function draw(){
    $("quickItems").replaceChildren(...order.map((key,i)=>{
      const line=node("div","preference",""),label=node("label","",quickNames[key]),check=document.createElement("input");
      check.type="checkbox";check.checked=!treePrefs["hide"+key];
      check.onchange=()=>{treePrefs["hide"+key]=!check.checked;persistTree();drawTree()};
      label.prepend(check);line.append(label);
      for(const d of [-1,1]){
        const move=command(d<0?"↑":"↓",()=>{
          order.splice(i,1);order.splice(i+d,0,key);persistTree();drawTree();draw();
        });
        move.disabled=!order[i+d];move.title=d<0?"上移":"下移";line.append(move);
      }
      return line;
    }));
  }
  draw();$("quickDialog").showModal();
};
$("quickDialog").querySelector("button").onclick=()=>$("quickDialog").close();
$("filterMenu").append(icon("filter"));
$("listOptions").addEventListener("click",e=>{if(e.target.closest("button"))$("listOptions").hidePopover()});
function refreshView(){
  const ids=account?[account]:accounts.map(a=>a.account_id);
  if(!["sent","drafts"].includes(view))return sync(ids,folder);
  const targets=new Map(ids.map(id=>[id,entries(id).filter(f=>f.role===view).map(f=>f.name)]).filter(([,names])=>names.length));
  if(!targets.size){$("notice").textContent="尚未发现对应目录，请先刷新收件箱。";return}
  return sync([...targets.keys()],folder,targets);
}
function viewQuery(options={}){
  return {account,folder,view,term:$("search").value.trim(),filter,flat:false,...options};
}
function queryPage(options={}){
  return invoke("mail_view",{query:viewQuery(options)});
}
function setUnread(n){
  $("count").textContent=n+" 封未读";
  $("readAll").disabled=!n;
}
