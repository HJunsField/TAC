import {removePane,type SplitLayout} from './splitLayout.ts';
export type ViewState={order:readonly string[];hidden:ReadonlySet<string>;selected:string|null;split:SplitLayout|null};
const validKey=(key:string)=>typeof key==='string'&&(key==='serial:mock'||/^ssh:[^\u0000-\u001f]+$/.test(key)||/^sftp:[^\u0000-\u001f]+$/.test(key));
const tabToPane=(key:string)=>key.startsWith('ssh:')?key.slice(4):key.startsWith('sftp:')?key:null;
const paneToTab=(id:string)=>id.startsWith('sftp:')?id:'ssh:'+id;
export function visibleTabOrder(state:ViewState):string[]{return state.order.filter(k=>!state.hidden.has(k))}
function valid(state:ViewState){return new Set(state.order).size===state.order.length&&state.order.every(validKey)&&[...state.hidden].every(k=>state.order.includes(k))&&(state.selected===null||state.order.includes(state.selected)&&!state.hidden.has(state.selected))&&(!state.split||state.split.ids.every(id=>state.order.includes(paneToTab(id))&&!state.hidden.has(paneToTab(id))))}
export function hideViews(state:ViewState,anchor:string,scope:'current'|'all'):ViewState|null{
 if(!valid(state)||!['current','all'].includes(scope)||!state.order.includes(anchor)||state.hidden.has(anchor))return null;
 const before=visibleTabOrder(state),remove=new Set(scope==='all'?before:[anchor]),hidden=new Set(state.hidden);
 let split=state.split;for(const k of remove){hidden.add(k);const id=tabToPane(k);if(id)split=removePane(split,id)}
 let selected=state.selected;if(selected&&remove.has(selected)){
  const activePane=tabToPane(selected);const first=activePane&&state.split?.ids.includes(activePane)?state.split.ids.find(id=>!remove.has(paneToTab(id))):undefined;const index=before.indexOf(selected);
  selected=first?paneToTab(first):before.slice(index+1).find(k=>!remove.has(k))??before.slice(0,index).reverse().find(k=>!remove.has(k))??null;
 }
 return{order:state.order,hidden,selected,split};
}
export function revealView(state:ViewState,key:string):ViewState|null{
 if(!valid(state)||!state.order.includes(key))return null;const hidden=new Set(state.hidden);hidden.delete(key);return{order:state.order,hidden,selected:key,split:state.split};
}