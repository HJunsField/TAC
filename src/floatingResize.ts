// In-app floating dialogs only; native child window frames remain OS-owned.
import {movedUtilityBox,maximizedUtilityBox} from './utilityWindowGeometry';
import './utilityWindow.css';
const targets='.connect,.appearance-panel,.known-hosts-panel,.session-log-panel,.paste-review-panel,.trust-dialog,.diagnostics-panel';
export type Edge='n'|'s'|'e'|'w'|'ne'|'nw'|'se'|'sw';
export type Box={left:number;top:number;width:number;height:number};
const margin=8,edgeSize=7;
export function resizedBox(box:Box,edge:Edge,dx:number,dy:number,vw:number,vh:number):Box{
 const minW=Math.min(300,vw-2*margin),minH=Math.min(180,vh-2*margin);
 let l=box.left,t=box.top,r=l+box.width,b=t+box.height;
 if(edge.includes('w'))l=Math.max(margin,Math.min(r-minW,l+dx));
 if(edge.includes('e'))r=Math.min(vw-margin,Math.max(l+minW,r+dx));
 if(edge.includes('n'))t=Math.max(margin,Math.min(b-minH,t+dy));
 if(edge.includes('s'))b=Math.min(vh-margin,Math.max(t+minH,b+dy));
 return {left:l,top:t,width:r-l,height:b-t};
}
function edgeAt(r:DOMRect,x:number,y:number):Edge|null{
 if(x<r.left||x>r.right||y<r.top||y>r.bottom)return null;
 const h=x-r.left<=edgeSize?'w':r.right-x<=edgeSize?'e':'',v=y-r.top<=edgeSize?'n':r.bottom-y<=edgeSize?'s':'';
 return (v+h||null) as Edge|null;
}
export function boxOf(r:DOMRect):Box{return {left:r.left,top:r.top,width:r.width,height:r.height}}
export function applyFloatingBox(panel:HTMLElement,b:Box){Object.assign(panel.style,{position:'fixed',left:b.left+'px',top:b.top+'px',right:'auto',bottom:'auto',width:b.width+'px',height:b.height+'px',maxWidth:'none',maxHeight:'none',minWidth:'0',minHeight:'0',margin:'0',transform:'none'});panel.dataset.tacFloatingSized='true'}
export function installFloatingResize(doc:Document){
 const win=doc.defaultView;if(!win)return()=>{};
 let drag:{panel:HTMLElement,id:number,edge:Edge|'move',box:Box,x:number,y:number,style:string|null,sized:string|undefined}|null=null,hover:HTMLElement|null=null;
 function clearHover(){hover?.removeAttribute('data-tac-float-edge');hover=null}
 function finish(cancel=false){if(!drag)return;const d=drag;drag=null;delete doc.documentElement.dataset.tacFloatCursor;if(cancel){if(d.style===null)d.panel.removeAttribute('style');else d.panel.setAttribute('style',d.style);if(d.sized===undefined)delete d.panel.dataset.tacFloatingSized;else d.panel.dataset.tacFloatingSized=d.sized}try{if(d.panel.hasPointerCapture(d.id))d.panel.releasePointerCapture(d.id)}catch{}clearHover()}
 function target(e:PointerEvent){const p=e.target instanceof Element?e.target.closest<HTMLElement>(targets):null;return p&&p.getClientRects().length>0&&p.dataset.tacTaskWindow!=='maximized'&&p.dataset.tacTaskWindow!=='minimized'?p:null}
 function move(e:PointerEvent){if(drag){if(e.pointerId!==drag.id)return;if(!drag.panel.isConnected||e.isTrusted&&(e.buttons&1)===0){finish(true);return}applyFloatingBox(drag.panel,drag.edge==='move'?movedUtilityBox(drag.box,e.clientX-drag.x,e.clientY-drag.y,win!.innerWidth,win!.innerHeight):resizedBox(drag.box,drag.edge,e.clientX-drag.x,e.clientY-drag.y,win!.innerWidth,win!.innerHeight));e.preventDefault();return}const p=target(e);if(!p){clearHover();return}const edge=edgeAt(p.getBoundingClientRect(),e.clientX,e.clientY);if(hover===p&&p.dataset.tacFloatEdge===edge)return;clearHover();if(edge){p.dataset.tacFloatEdge=edge;hover=p}}
 function down(e:PointerEvent){if(e.button!==0||e.isPrimary===false||drag)return;const p=target(e);if(!p)return;const rect=p.getBoundingClientRect(),boundary=edgeAt(rect,e.clientX,e.clientY),hit=e.target instanceof Element?e.target:null;if(p.dataset.tacTaskWindow&&hit?.closest('button,input,select,textarea,a,[role=button]'))return;const title=hit?.closest('[data-tac-task-title]');const moveTitle=p.dataset.tacTaskWindow==='normal'&&title&&p.contains(title)&&!hit?.closest('button,input,select,textarea,a,[contenteditable=true],[role=button]');const edge=boundary||(moveTitle?'move':null);if(!edge)return;e.preventDefault();e.stopPropagation();drag={panel:p,id:e.pointerId,edge,box:boxOf(rect),x:e.clientX,y:e.clientY,style:p.getAttribute('style'),sized:p.dataset.tacFloatingSized};doc.documentElement.dataset.tacFloatCursor=edge;try{p.setPointerCapture(e.pointerId)}catch{}}
 function up(e:PointerEvent){if(drag?.id===e.pointerId)finish()}
 function cancel(e:PointerEvent){if(drag?.id===e.pointerId)finish(true)}
 function key(e:KeyboardEvent){if(drag&&e.key==='Escape'){e.preventDefault();e.stopImmediatePropagation();finish(true);return}if(!e.altKey||!e.shiftKey||!['ArrowLeft','ArrowRight','ArrowUp','ArrowDown'].includes(e.key))return;const panel=e.target instanceof Element?e.target.closest<HTMLElement>(targets):null;if(!panel||panel.dataset.tacTaskWindow==='maximized'||panel.dataset.tacTaskWindow==='minimized')return;e.preventDefault();const horizontal=e.key==='ArrowLeft'||e.key==='ArrowRight',delta=e.key==='ArrowLeft'||e.key==='ArrowUp'?-20:20;applyFloatingBox(panel,resizedBox(boxOf(panel.getBoundingClientRect()),horizontal?'e':'s',horizontal?delta:0,horizontal?0:delta,win!.innerWidth,win!.innerHeight))}
 function blur(){finish(true);clearHover()}
 function resize(){finish(true);for(const p of Array.from(doc.querySelectorAll<HTMLElement>('[data-tac-floating-sized=true]'))){if(!p.getClientRects().length||p.dataset.tacTaskWindow==='minimized')continue;if(p.dataset.tacTaskWindow==='maximized'){applyFloatingBox(p,maximizedUtilityBox(win!.innerWidth,win!.innerHeight));continue}const r=p.getBoundingClientRect(),w=Math.max(1,Math.min(r.width,win!.innerWidth-2*margin)),h=Math.max(1,Math.min(r.height,win!.innerHeight-2*margin));applyFloatingBox(p,{width:w,height:h,left:Math.max(margin,Math.min(r.left,win!.innerWidth-w-margin)),top:Math.max(margin,Math.min(r.top,win!.innerHeight-h-margin))})}}
 doc.addEventListener('pointerdown',down,true);doc.addEventListener('pointermove',move,{capture:true,passive:false});doc.addEventListener('pointerup',up,true);doc.addEventListener('pointercancel',cancel,true);doc.addEventListener('lostpointercapture',cancel,true);doc.addEventListener('keydown',key,true);win.addEventListener('blur',blur);win.addEventListener('resize',resize);
 return()=>{blur();doc.removeEventListener('pointerdown',down,true);doc.removeEventListener('pointermove',move,true);doc.removeEventListener('pointerup',up,true);doc.removeEventListener('pointercancel',cancel,true);doc.removeEventListener('lostpointercapture',cancel,true);doc.removeEventListener('keydown',key,true);win.removeEventListener('blur',blur);win.removeEventListener('resize',resize)}
}
