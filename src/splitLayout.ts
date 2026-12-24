// Renderer-only SSH pane topology. No actor creation, detach, close or IPC authority.
export const MAX_SPLIT_PANES=8,MAX_SPLIT_COLUMNS=4,MAX_SPLIT_ROWS=2;
export type Direction='row'|'column';export type DropEdge='left'|'right'|'top'|'bottom';
export type PaneNode={kind:'leaf';id:string}|{kind:'branch';direction:Direction;ratio:number;first:PaneNode;second:PaneNode};
export type GridFill={order:string[];columns:number;rows:1|2;widths:number[];rowRatio:number};
export type SplitLayout={ids:string[];direction:Direction;ratio:number;tree:Extract<PaneNode,{kind:'branch'}>;gridFill?:GridFill};
export type Rect={x:number;y:number;w:number;h:number};export type Divider={path:string;direction:Direction;ratio:number;rect:Rect};
const leaf=(id:string):PaneNode=>({kind:'leaf',id});const ratio=(n:number)=>Math.max(.22,Math.min(.78,n));
const branch=(direction:Direction,r:number,first:PaneNode,second:PaneNode):Extract<PaneNode,{kind:'branch'}>=>({kind:'branch',direction,ratio:ratio(r),first,second});
export function paneIds(n:PaneNode):string[]{return n.kind==='leaf'?[n.id]:[...paneIds(n.first),...paneIds(n.second)]}
function layout(n:PaneNode|null):SplitLayout|null{if(!n||n.kind==='leaf')return null;const ids=paneIds(n);if(ids.length>MAX_SPLIT_PANES||new Set(ids).size!==ids.length)throw Error('invalid split topology');return{ids,direction:n.direction,ratio:n.ratio,tree:n}}
export function pairSplit(first:string,second:string,direction:Direction,r=.5):SplitLayout{if(!first||!second||first===second||!Number.isFinite(r))throw Error('invalid split pair');return layout(branch(direction,r,leaf(first),leaf(second)))!}
function remove(n:PaneNode,id:string):PaneNode|null{if(n.kind==='leaf')return n.id===id?null:n;const a=remove(n.first,id),b=remove(n.second,id);return a&&b?branch(n.direction,n.ratio,a,b):a||b}
export function removePane(current:SplitLayout|null,id:string):SplitLayout|null{if(!current||!current.ids.includes(id))return current;if(current.gridFill){const order=current.gridFill.order.filter(x=>x!==id);return order.length<2?null:orderedGridLayout(order)}return layout(remove(current.tree,id))}
function insert(n:PaneNode,target:string,source:string,edge:DropEdge):PaneNode{if(n.kind==='leaf'){if(n.id!==target)return n;const dir=edge==='left'||edge==='right'?'row':'column';return edge==='left'||edge==='top'?branch(dir,.5,leaf(source),n):branch(dir,.5,n,leaf(source))}return branch(n.direction,n.ratio,insert(n.first,target,source,edge),insert(n.second,target,source,edge))}
/** Conservative guillotine-grid extent; identity/ratio-independent, including legacy workspace nodes. */
export type GridNode={kind:'leaf'}|{kind:'branch';direction:Direction;first:GridNode;second:GridNode};
export function splitGrid(n:GridNode):{columns:number;rows:number}{let count=0;function walk(v:GridNode,d:number):{columns:number;rows:number}{if(!v||d>7||++count>15)return{columns:Infinity,rows:Infinity};if(v.kind==='leaf')return{columns:1,rows:1};if(v.kind!=='branch'||(v.direction!=='row'&&v.direction!=='column'))return{columns:Infinity,rows:Infinity};const a=walk(v.first,d+1),b=walk(v.second,d+1);return v.direction==='row'?{columns:a.columns+b.columns,rows:Math.max(a.rows,b.rows)}:{columns:Math.max(a.columns,b.columns),rows:a.rows+b.rows}}return walk(n,0)}
export function splitGridAllowed(n:GridNode):boolean{const g=splitGrid(n);return g.columns<=MAX_SPLIT_COLUMNS&&g.rows<=MAX_SPLIT_ROWS}
function legalLayout(n:PaneNode):DropPlan{const next=layout(n)!;return splitGridAllowed(next.tree)?{ok:true,layout:next}:{ok:false,reason:'shape'}}
/** Only the new pane's contiguous axis branches are rebalanced, preserving visual leaf order and unrelated ratios. */
export function rebalanceInsertedAxis(current:SplitLayout,actor:string,direction:Direction):SplitLayout{
 function flatten(n:PaneNode):PaneNode[]{return n.kind==='branch'&&n.direction===direction?[...flatten(n.first),...flatten(n.second)]:[n]}
 function balanced(parts:PaneNode[]):PaneNode{if(parts.length===1)return parts[0];const m=Math.floor(parts.length/2);return branch(direction,m/parts.length,balanced(parts.slice(0,m)),balanced(parts.slice(m)))}
 function walk(n:PaneNode):PaneNode{if(n.kind==='leaf'||!paneIds(n).includes(actor))return n;const next=branch(n.direction,n.ratio,walk(n.first),walk(n.second));return n.direction===direction?balanced(flatten(next)):next}
 return layout(walk(current.tree))!
}
export type DropPlan={ok:true;layout:SplitLayout}|{ok:false;reason:'same'|'target'|'limit'|'shape'|'other-group'|'space'};
/** Inactive ordinary tabs never silently replace a hidden split group. Existing pane movement preserves membership. */
export function planPaneDrop(current:SplitLayout|null,active:string|null,source:string,target:string,edge:DropEdge):DropPlan{
 if(!source||!target||source===target)return{ok:false,reason:'same'};
 if(current){if(!active||!current.ids.includes(active))return{ok:false,reason:'other-group'};if(!current.ids.includes(target))return{ok:false,reason:'target'};if(!current.ids.includes(source)&&current.ids.length>=MAX_SPLIT_PANES)return{ok:false,reason:'limit'};
  const rest=remove(current.tree,source);if(!rest||!paneIds(rest).includes(target))return{ok:false,reason:'target'};return legalLayout(insert(rest,target,source,edge));}
 if(target!==active)return{ok:false,reason:'target'};return legalLayout(insert(leaf(target),target,source,edge));
}
export function resizeSplit(current:SplitLayout,path:string,value:number):SplitLayout{if(!Number.isFinite(value))return current;
 if(current.gridFill){const g=current.gridFill;if(path==='grid-row'&&g.rows===2)return orderedGridLayout(g.order,g.widths,ratio(value))!;const m=/^grid-col-([0-2])$/.exec(path);if(!m)return current;const i=Number(m[1]);if(i>=g.columns-1)return current;const widths=[...g.widths],total=widths[i]+widths[i+1];widths[i]=total*ratio(value);widths[i+1]=total-widths[i];return orderedGridLayout(g.order,widths,g.rowRatio)!;}
 if(!/^([01]{0,7})$/.test(path))return current;function edit(n:PaneNode,p:string):PaneNode{if(n.kind==='leaf')return n;if(!p)return branch(n.direction,value,n.first,n.second);return p[0]==='0'?branch(n.direction,n.ratio,edit(n.first,p.slice(1)),n.second):branch(n.direction,n.ratio,n.first,edit(n.second,p.slice(1)))}return layout(edit(current.tree,path))!}
export function splitGeometry(current:SplitLayout):{panes:Record<string,Rect>;dividers:Divider[];blanks:Rect[]}{const panes:Record<string,Rect>=Object.create(null),dividers:Divider[]=[],blanks:Rect[]=[];
 if(current.gridFill){const g=current.gridFill,cells=gridCells(g.order.length);let x=0;for(let c=0;c<g.columns;c++){const w=g.widths[c];for(let r=0;r<g.rows;r++){const index=cells.findIndex(p=>p.column===c&&p.row===r),h=g.rows===1?1:r===0?g.rowRatio:1-g.rowRatio,rect={x,y:r===0?0:g.rowRatio,w,h};if(index<0)blanks.push(rect);else panes[g.order[index]]=rect}if(c<g.columns-1){const span=w+g.widths[c+1];dividers.push({path:'grid-col-'+c,direction:'row',ratio:w/span,rect:{x,y:0,w:span,h:1}})}x+=w}if(g.rows===2)dividers.push({path:'grid-row',direction:'column',ratio:g.rowRatio,rect:{x:0,y:0,w:1,h:1}});return{panes,dividers,blanks}}function walk(n:PaneNode,r:Rect,path:string){if(n.kind==='leaf'){panes[n.id]=r;return}dividers.push({path,direction:n.direction,ratio:n.ratio,rect:r});const a=n.direction==='row'?{...r,w:r.w*n.ratio}:{...r,h:r.h*n.ratio};const b=n.direction==='row'?{...r,x:r.x+a.w,w:r.w-a.w}:{...r,y:r.y+a.h,h:r.h-a.h};walk(n.first,a,path+'0');walk(n.second,b,path+'1')}walk(current.tree,{x:0,y:0,w:1,h:1},'');return{panes,dividers,blanks}}
/** Nearest of four edge zones. Central 50% is a deliberate no-drop area. */
export function edgeDrop(x:number,y:number,w:number,h:number):DropEdge|null{if(![x,y,w,h].every(Number.isFinite)||w<=0||h<=0||x<0||y<0||x>w||y>h)return null;const edges:[DropEdge,number][]=[['left',x/w],['right',1-x/w],['top',y/h],['bottom',1-y/h]];edges.sort((a,b)=>a[1]-b[1]);return edges[0][1]<=.25?edges[0][0]:null}
/** At least 132x86 CSS px per pane at the current viewport; refuse undersized splits, not ordinary tabs. */
export function fitsSplit(current:SplitLayout,width:number,height:number):boolean{return splitGridAllowed(current.tree)&&Number.isFinite(width)&&Number.isFinite(height)&&Object.values(splitGeometry(current).panes).every(r=>r.w*width>=132&&r.h*height>=86)}

/** Ordered visual fill: first row starts 1,2; fill 3,4 below; each later column fills top then bottom.
 * No blank becomes a fake pane ID, actor, or persisted session. */
const GRID_CELLS=[{column:0,row:0},{column:1,row:0},{column:0,row:1},{column:1,row:1},{column:2,row:0},{column:2,row:1},{column:3,row:0},{column:3,row:1}] as const;
export function gridCells(count:number){return GRID_CELLS.slice(0,count)}
export function orderedGridLayout(order:readonly string[],weights?:readonly number[],rowRatio=.5):SplitLayout|null{
 if(order.length<2||order.length>MAX_SPLIT_PANES||order.some(id=>!id)||new Set(order).size!==order.length)return null;
 const cells=gridCells(order.length),columns=Math.max(...cells.map(p=>p.column))+1,rows:1|2=order.length<3?1:2;
 let widths=Array.from({length:columns},()=>1/columns);
 if(weights?.length===columns&&weights.every(v=>Number.isFinite(v)&&v>0)){const total=weights.reduce((n,v)=>n+v,0);if(Number.isFinite(total))widths=weights.map(v=>v/total)}
 const row=ratio(Number.isFinite(rowRatio)?rowRatio:.5),parts:PaneNode[]=[];
 for(let c=0;c<columns;c++){const a=cells.findIndex(p=>p.column===c&&p.row===0),b=cells.findIndex(p=>p.column===c&&p.row===1);parts.push(b<0?leaf(order[a]):branch('column',row,leaf(order[a]),leaf(order[b])))}
 function join(start:number,end:number):PaneNode{if(end-start===1)return parts[start];const mid=Math.floor((start+end)/2),left=widths.slice(start,mid).reduce((a,b)=>a+b,0),sum=widths.slice(start,end).reduce((a,b)=>a+b,0);return branch('row',left/sum,join(start,mid),join(mid,end))}
 const out=layout(join(0,columns));return out?{...out,ids:[...order],gridFill:{order:[...order],columns,rows,widths,rowRatio:row}}:null
}
export function appendOrderedGrid(current:SplitLayout|null,target:string,actor:string):SplitLayout|null{
 const old=current?.gridFill;if(current&&!old)return null;if(!target||!actor||target===actor||old?.order.includes(actor)||old&&!old.order.includes(target))return null;
 const order=old?[...old.order,actor]:[target,actor];const next=orderedGridLayout(order);if(!next||!old)return next;
 const cols=next.gridFill!.columns;if(cols===old.columns)return orderedGridLayout(order,old.widths,old.rowRatio);
 return orderedGridLayout(order,[...old.widths.map(v=>v*old.columns/cols),1/cols],old.rowRatio)
}
export function splitShape(n:PaneNode):string{return n.kind==='leaf'?JSON.stringify(n.id):'['+n.direction+','+splitShape(n.first)+','+splitShape(n.second)+']'}

/** Only call with previously validated metadata mapped to exact new owned actor IDs. */
export function splitFromTree(node:PaneNode):SplitLayout{const out=layout(node);if(!out)throw Error('invalid workspace split tree');return out}

// Visually exchange occupied slots without changing geometry or actor ownership.
export function replacePaneSlot(current:SplitLayout,source:string,target:string):SplitLayout|null{
 if(!source||source===target||!current.ids.includes(target))return null;
 const swap=current.ids.includes(source), rename=(id:string)=>id===target?source:swap&&id===source?target:id;
 if(current.gridFill){const g=current.gridFill;return orderedGridLayout(g.order.map(rename),g.widths,g.rowRatio)}
 function walk(n:PaneNode):PaneNode{return n.kind==='leaf'?leaf(rename(n.id)):{...n,first:walk(n.first),second:walk(n.second)}}
 return layout(walk(current.tree));
}
