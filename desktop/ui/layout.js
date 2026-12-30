"use strict";
(()=>{
  const body=document.body;
  const panes=[
    {name:"side",min:190,max:320,initial:200},
    {name:"list",min:300,max:520,initial:310}
  ];
  const clamp=(n,min,max)=>Math.max(min,Math.min(max,n));
  function load(key){
    try{return localStorage.getItem(key)}catch{return null}
  }
  const panel=$("appearanceDialog");
  const defaults={sideWidth:200,listWidth:310,collapsed:false,density:"standard"};
  let prefs;
  try{prefs=JSON.parse(load("mailLayout"))}catch{}
  if(!prefs||typeof prefs!=="object"){
    prefs={sideWidth:Number(load("sideWidth")),listWidth:Number(load("listWidth")),
      collapsed:load("collapsed")==="true"};
  }
  prefs.collapsed=prefs.collapsed===true;
  if(!["compact","relaxed"].includes(prefs.density))prefs.density="standard";
  function persist(key,value){
    try{
      localStorage.setItem(key,value);
      $("appearanceStatus").textContent="";
      return true;
    }catch{
      $(panel.open?"appearanceStatus":"notice").textContent="无法保存设置，已恢复原设置。";
      return false;
    }
  }
  function updatePrefs(changes){
    const next={...prefs,...changes};
    if(!persist("mailLayout",JSON.stringify(next)))return false;
    prefs=next;
    return true;
  }
  for(const p of panes){
    p.grip=$(p.name+"Grip");
    p.width=clamp(Number(prefs[p.name+"Width"])||p.initial,p.min,p.max);
    prefs[p.name+"Width"]=p.width;
  }
  let compact,collapsed;
  function layout(){
    const width=innerWidth;
    if(compact!==(width<930)){
      compact=width<930;
      collapsed=compact||prefs.collapsed;
    }
    const single=width<(collapsed?740:930);
    body.classList.toggle("collapsed",collapsed);
    body.classList.toggle("single",single);
    let remaining=width;
    for(const p of panes){
      const side=p.name==="side";
      const reserve=single?400:side?740:440;
      p.limit=clamp(remaining-reserve,p.min,p.max);
      p.actual=Math.min(p.width,p.limit);
      body.style.setProperty("--"+p.name+"-width",p.actual+"px");
      p.grip.setAttribute("aria-valuemin",p.min);
      p.grip.setAttribute("aria-valuemax",p.limit);
      p.grip.setAttribute("aria-valuenow",p.actual);
      if(!side||!collapsed)remaining-=p.actual;
    }
  }
  function toggle(){
    if(!compact&&!updatePrefs({collapsed:!collapsed}))return;
    collapsed=!collapsed;
    layout();
    $(collapsed?"expand":"collapse").focus();
  }
  $("collapse").onclick=$("expand").onclick=toggle;
  function applyDensity(){
    const scroll=$("scroll"),first=$("rows").firstElementChild;
    const offset=first?.offsetHeight?scroll.scrollTop/first.offsetHeight:0;
    body.dataset.density=prefs.density;
    if(first&&first.offsetHeight)scroll.scrollTop=offset*first.offsetHeight;
  }
  function syncOptions(){
    const options={theme:themePreference(),density:prefs.density,bodyMode:bodyMode()};
    for(const input of panel.querySelectorAll("input")){
      input.checked=input.value===options[input.name];
    }
  }
  $("drafts").prepend(icon("drafts"));
  $("fileCenter").prepend(icon("attachment"));
  $("appSettings").prepend(icon("gear"));
  $("accountOptions").addEventListener("click",e=>{
    if(e.target.closest("button"))panel.close();
  },true);
  const check=$("checkUpdate"),install=$("installUpdate"),status=$("updateStatus");
  let nextVersion=null;
  check.onclick=async()=>{
    check.disabled=true;
    install.hidden=true;
    status.textContent="正在检查 GitHub 发布版本…";
    try{
      nextVersion=await invoke("check_update");
      status.textContent=nextVersion?"发现新版本 "+nextVersion:"当前已是最新版本。";
      install.hidden=!nextVersion;
    }catch(e){status.textContent=String(e)}
    finally{check.disabled=false}
  };
  install.onclick=async()=>{
    if(!nextVersion || !await ask("更新到 "+nextVersion+"？","下载并校验后会退出应用，启动 Windows x64 安装向导。请先保存草稿并关闭写信窗口。免安装版不会被原地替换。"))return;
    check.disabled=install.disabled=true;
    status.textContent="正在下载并校验安装包…";
    try{
      await invoke("install_update",{version:nextVersion});
      status.textContent="正在启动安装向导…";
    }catch(e){status.textContent=String(e)}
    finally{check.disabled=install.disabled=false}
  };
  window.__TAURI__.app.getVersion().then(v=>$("appVersion").textContent="v"+v)
    .catch(()=>status.textContent="无法读取当前版本。");
  $("appSettings").onclick=()=>{
    $("appearanceStatus").textContent="";
    syncOptions();
    panel.showModal();
  };
  panel.onchange=e=>{
    const {name,value}=e.target;
    if(name==="bodyMode"){
      if(persist(name,value))renderBodyMode?.(value==="formatted");
    }else if(name==="theme"){
      if(persist("theme",value))applyTheme();
    }else if(name==="density"&&updatePrefs({density:value}))applyDensity();
    syncOptions();
  };
  $("resetLayout").onclick=()=>{
    if(!updatePrefs(defaults))return;
    for(const p of panes)p.width=p.initial;
    collapsed=compact;
    layout();
    applyDensity();
    syncOptions();
    $("appearanceStatus").textContent="已恢复默认布局。";
  };
  $("appearanceDone").onclick=()=>panel.close();
  panel.onclose=()=>{if(collapsed)$("expand").focus()};
  for(const p of panes){
    const grip=p.grip;
    function saveWidth(){
      const key=p.name+"Width";
      if(!updatePrefs({[key]:p.width})){
        p.width=prefs[key];
        layout();
      }
    }
    function resize(n){
      p.width=clamp(n,p.min,p.limit);
      layout();
    }
    grip.onpointerdown=e=>{
      if(e.button!==0)return;
      grip.setPointerCapture(e.pointerId);
      body.classList.add("resizing");
      const start=e.clientX, size=p.actual;
      grip.onpointermove=move=>resize(size+move.clientX-start);
    };
    grip.onlostpointercapture=()=>{
      grip.onpointermove=null;
      body.classList.remove("resizing");
      saveWidth();
    };
    grip.ondblclick=()=>{
      p.width=p.initial;
      saveWidth();
      layout();
    };
    grip.onkeydown=e=>{
      const widths={ArrowLeft:p.actual-10,ArrowRight:p.actual+10,Home:p.min,End:p.limit};
      if(!Object.hasOwn(widths,e.key))return;
      e.preventDefault();
      resize(widths[e.key]);
      saveWidth();
    };
  }
  $("rows").onkeydown=e=>{
    if(e.isComposing||e.altKey||e.ctrlKey||e.metaKey)return;
    const row=e.target.closest(".row");
    if(!row)return;
    const target={ArrowUp:row.previousElementSibling,ArrowDown:row.nextElementSibling,
      Home:$("rows").firstElementChild,End:$("rows").lastElementChild}[e.key];
    if(!target)return;
    e.preventDefault();
    target.focus({preventScroll:true});
    target.scrollIntoView({block:"nearest"});
  };
  addEventListener("resize",layout);
  applyDensity();
  layout();
})();
