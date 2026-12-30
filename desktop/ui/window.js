"use strict";
(()=>{
  const win=window.__TAURI__.window.getCurrentWindow();
  const maximize=$("winMax");
  $("winMin").onclick=()=>win.minimize();
  maximize.onclick=()=>win.toggleMaximize();
  $("winClose").onclick=()=>win.close();

  async function syncMaximized(){
    const maximized=await win.isMaximized();
    maximize.classList.toggle("maximized",maximized);
    maximize.title=maximized?"还原":"最大化";
    maximize.setAttribute("aria-label",maximize.title);
  }
  window.addEventListener("resize",syncMaximized);
  syncMaximized();

  const reader=document.querySelector("main header");
  const search=document.querySelector("section header");
  const controls=$("windowControls");
  function placeControls(){
    const header=document.body.matches(".single:not(.reading)")?search:reader;
    if(controls.parentElement!==header)header.append(controls);
  }
  new MutationObserver(placeControls).observe(document.body,{attributeFilter:["class"]});
  placeControls();

  // Keep a draggable gap even when the list expands or the back button appears.
  const tools=$("tools"),more=$("moreTools"),menu=$("toolMenu");
  const actions=[...tools.querySelectorAll(":scope > button:not(#moreTools)")];
  for(const button of actions.slice(0,6)){
    button.title=button.textContent;
    button.setAttribute("aria-label",button.title);
    button.replaceChildren(icon(button.id==="starred"?"flagged":button.id),node("span","",button.title));
  }
  function fitActions(){
    if(tools.hidden||!reader.clientWidth)return;
    const space=reader.clientWidth-controls.offsetWidth-$("back").offsetWidth-60;
    const count=Math.max(1,Math.min(6,Math.floor(space/32)-1));
    if(menu.childElementCount===actions.length-count)return;
    menu.hidePopover();
    actions.forEach((button,i)=>{
      if(i<count)tools.insertBefore(button,more);
      else menu.append(button);
    });
    more.hidden=count===actions.length;
  }
  menu.addEventListener("click",e=>{
    if(e.target.closest("button"))menu.hidePopover();
  });
  const observer=new ResizeObserver(fitActions);
  observer.observe(reader);
  observer.observe(tools);
})();
