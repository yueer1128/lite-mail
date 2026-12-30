"use strict";
const paths={
  attachment:"M21 11 11 21a6 6 0 0 1-8-9L13 2a4 4 0 0 1 6 6L9 18a2 2 0 0 1-3-3l10-10",
  gear:"M10 2h4l.6 2.6 2 .9 2.4-1.3 2 3.5-2 1.8v4.9l2 1.9-2 3.5-2.4-1.3-2 .9L14 22h-4l-.6-2.6-2-.9L5 19.8l-2-3.5 2-1.9V9.5L3 7.7l2-3.5 2.4 1.3 2-.9ZM15.5 12a3.5 3.5 0 1 1-7 0 3.5 3.5 0 1 1 7 0",
  reply:"M10 4 2 12l8 8v-5q8 0 12 5-1-11-12-11Z",
  replyAll:"M8 5 1 12l7 7 M14 5l-7 7 7 7v-5q5 0 9 5-1-9-9-9Z",
  forward:"M14 4l8 8-8 8v-5q-8 0-12 5Q3 9 14 9Z",
  trash:"M3 6h18M9 6V3h6v3M6 6l1 15h10l1-15M10 10v7m4-7v7",
  archive:"M2 4h20v4H2zM4 8v12h16V8M9 12h6",
  filter:"M3 4h18v3l-7 7v7l-4-2v-5L3 7Z",
  inbox:"M2 13l5-9h10l5 9v6H2ZM2 13h6l2 3h4l2-3h6",
  unread:"M21 10v9H3V5h12M3 6l9 6 5-3M22 5a2.5 2.5 0 1 1-5 0 2.5 2.5 0 1 1 5 0",
  flagged:"M5 22V3h14v11H5",
  drafts:"M5 2h9l5 5v15H5ZM14 2v6h5M9 12h6M9 16h6",
  sent:"M2 3l20 9-20 9 4-9ZM6 12h7",
  junk:"M8 2h8l6 6v8l-6 6H8l-6-6V8ZM8 12h8",
  folder:"M2 5h8l2 3h10v12H2Z",
  arrow:"M9 6l6 6-6 6",
  mail:"M2 5h20v14H2ZM2 6l10 7L22 6"
};
function icon(name){
  const ns="http://www.w3.org/2000/svg",svg=document.createElementNS(ns,"svg"),path=document.createElementNS(ns,"path");
  for(const [k,v] of Object.entries({viewBox:"0 0 24 24",width:17,height:17,fill:"none",stroke:"currentColor","stroke-width":1.7,"stroke-linejoin":"round","stroke-linecap":"round","aria-hidden":true}))svg.setAttribute(k,v);
  path.setAttribute("d",paths[name]);svg.append(path);return svg;
}
