"use strict";
const systemTheme=matchMedia("(prefers-color-scheme: dark)");
function themePreference(){
  try{
    const value=localStorage.getItem("theme");
    if(value==="light"||value==="dark")return value;
  }catch{}
  return "system";
}
function applyTheme(){
  const value=themePreference();
  document.documentElement.dataset.theme=value==="system"?(systemTheme.matches?"dark":"light"):value;
}
systemTheme.addEventListener("change",applyTheme);
window.addEventListener("storage",e=>{
  if(e.key==="theme"||e.key===null)applyTheme();
});
applyTheme();
