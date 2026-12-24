
import React from 'react';
import {ROOT,orderedFolders,folderPath,type Catalog,type FilterFolder} from './profileCatalog';
export const DRAG_MIME='application/x-tac-profile-ids';
export function FolderTree({catalog,selected,onSelect,all=false,onDropIds}:{catalog:Catalog;selected:FilterFolder;onSelect:(id:FilterFolder)=>void;all?:boolean;onDropIds?:(ids:string[],folderId:string|null)=>void}){
 const node=(id:string|null,label:string,depth:number)=>{
  const target=id===ROOT?null:id;
  return <button key={id??'all'} className={'folder-node '+(selected===id?'selected':'')} data-folder-id={id??'all'} type="button" aria-pressed={selected===id} style={{paddingLeft:8+depth*13}} onClick={()=>onSelect(id)}
   onDragOver={e=>{if(id!==null&&onDropIds&&Array.from(e.dataTransfer.types).includes(DRAG_MIME)){e.preventDefault();e.dataTransfer.dropEffect='move'}}}
   onDrop={e=>{if(id===null||!onDropIds)return;e.preventDefault();try{const raw=e.dataTransfer.getData(DRAG_MIME);if(raw.length>4096)return;const ids:unknown=JSON.parse(raw);if(Array.isArray(ids)&&ids.length>0&&ids.length<=64&&ids.every(x=>typeof x==='string'&&catalog.entries.some(p=>p.profileId===x)))onDropIds(ids,target)}catch{}}}>
   <svg viewBox="0 0 24 24" aria-hidden="true"><path d={id===null?'M4 6h16M4 12h16M4 18h16':'M3 7V5h7l2 2h9v13H3z'}/></svg><span title={label}>{label}</span>
  </button>
 };
 return <div className="folder-tree" aria-label="프로필 폴더">{all&&node(null,'전체 세션',0)}{node(ROOT,'미분류',0)}{orderedFolders(catalog.folders).map(({folder,depth})=>node(folder.id,folder.name,depth+1))}</div>
}
export function FolderOptions({catalog,exclude=new Set<string>()}:{catalog:Catalog;exclude?:Set<string>}){return <><option value={ROOT}>미분류</option>{orderedFolders(catalog.folders).filter(({folder})=>!exclude.has(folder.id)).map(({folder})=><option key={folder.id} value={folder.id}>{folderPath(catalog.folders,folder.id)}</option>)}</>}
