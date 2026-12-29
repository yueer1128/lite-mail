"use strict";
(()=>{
  const body=document.body;
  const panes=[
    {name:"side",min:190,max:320,initial:230},
    {name:"list",min:300,max:520,initial:380}
  ];
  const clamp=(n,min,max)=>Math.max(min,Math.min(max,n));
  function save(key,value){
    try{localStorage.setItem(key,String(value))}catch{}
  }
  function load(key){
    try{return localStorage.getItem(key)}catch{return null}
  }
  for(const p of panes){
    p.grip=$(p.name+"Grip");
    p.width=clamp(Number(load(p.name+"Width"))||p.initial,p.min,p.max);
  }
  let compact,collapsed;
  function layout(){
    const width=innerWidth;
    if(compact!==(width<930)){
      compact=width<930;
      collapsed=compact||load("collapsed")==="true";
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
    collapsed=!collapsed;
    if(!compact)save("collapsed",collapsed);
    layout();
    $(collapsed?"expand":"collapse").focus();
  }
  $("collapse").onclick=$("expand").onclick=toggle;
  for(const p of panes){
    const grip=p.grip;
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
      save(p.name+"Width",p.width);
    };
    grip.ondblclick=()=>{
      p.width=p.initial;
      save(p.name+"Width",p.width);
      layout();
    };
    grip.onkeydown=e=>{
      const widths={ArrowLeft:p.actual-10,ArrowRight:p.actual+10,Home:p.min,End:p.limit};
      if(!Object.hasOwn(widths,e.key))return;
      e.preventDefault();
      resize(widths[e.key]);
      save(p.name+"Width",p.width);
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
  layout();
})();
