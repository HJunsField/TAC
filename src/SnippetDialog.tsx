import {useEffect,useRef,useState, type ReactNode} from 'react';
import {invoke} from '@tauri-apps/api/core';
import {validComposeText,type SnippetRead} from './snippetCompose';
import {errorText} from './types';
import './snippetDialog.css';
import {UtilityModal} from './UtilityWindowChrome';
type Folder={id:string;generation:string;parentId:string|null;name:string};
type Row={id:string;generation:string;folderId:string|null;name:string;bytes:number;lines:number};
type Catalog={revision:number;folders:Folder[];snippets:Row[]};
type Read=SnippetRead & {folderId:string|null;name:string};
type Draft={kind:'snippet';old:Read|null;name:string;body:string;folderId:string|null;nonSecret:boolean}|{kind:'folder';old:Folder|null;name:string;parentId:string|null};
type Target={id:string;title:string;endpoint:string};
const SnippetIcon=({name}:{name:'plus'|'folder'|'edit'|'delete'|'search'|'input'})=>{const paths={plus:'M12 5v14M5 12h14',folder:'M3 6h7l2 2h9v12H3z M12 11v6M9 14h6',edit:'M4 17l4 3 12-12-4-4L4 16z M13 7l4 4',delete:'M4 6h16M9 6V3h6v3M6 6l1 15h10l1-15M10 10v7M14 10v7',search:'M10 4a6 6 0 1 0 0 12 6 6 0 0 0 0-12M15 15l5 5',input:'M3 5h18v14H3z M7 9l4 3-4 3M13 15h4'};return <svg viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="1.7" strokeLinecap="round" strokeLinejoin="round" aria-hidden="true"><path d={paths[name]}/></svg>};
export default function SnippetDialog({target,onClose,onCompose}:{target:Target;onClose:()=>void;onCompose:(selected:Read)=>void}){
 const [catalog,setCatalog]=useState<Catalog|null>(null),[search,setSearch]=useState(''),[folder,setFolder]=useState<string|null>(null),[draft,setDraft]=useState<Draft|null>(null),[selected,setSelected]=useState<Read|null>(null),[busy,setBusy]=useState(false),[error,setError]=useState(''),[deleteConfirm,setDeleteConfirm]=useState<{revision:number;kind:'snippet'|'folder';id:string;generation:string}|null>(null),[draftRevision,setDraftRevision]=useState(0);
 const seq=useRef(0),alive=useRef(true),current=useRef({search,folder});current.current={search,folder};
 useEffect(()=>{alive.current=true;return()=>{alive.current=false;seq.current++}},[]);
 function accept(value:Catalog){if(!alive.current)return;setCatalog(value);if(current.current.folder&&!value.folders.some(f=>f.id===current.current.folder))setFolder(null)}
 async function reload(query=search){const token=++seq.current;try{const value=await invoke<Catalog>('snippet_catalog',{search:query});if(alive.current&&seq.current===token)accept(value)}catch(e){if(alive.current&&seq.current===token)setError(errorText(e))}}
 useEffect(()=>{const t=setTimeout(()=>void reload(search),180);return()=>clearTimeout(t)},[search]);
 function path(id:string|null){if(!id||!catalog)return '미분류';const names:string[]=[];let cur:string|null=id;for(let i=0;cur&&i<4;i++){const found:Folder|undefined=catalog.folders.find(f=>f.id===cur);if(!found)break;names.unshift(found.name);cur=found.parentId}return names.join(' / ')||'미분류'}
 function folderOptions(){return <><option value="">미분류</option>{catalog?.folders.map(f=><option key={f.id} value={f.id}>{path(f.id)}</option>)}</>}
 const [collapsed,setCollapsed]=useState<Set<string>>(()=>new Set());
 async function read(row:Row){if(!catalog||draft||busy)return;setBusy(true);setError('');try{const value=await invoke<Read>('snippet_read',{req:{expectedRevision:catalog.revision,id:row.id,generation:row.generation}});if(alive.current){setSelected(value);setDeleteConfirm(null)}}catch(e){if(alive.current){setSelected(null);setError(errorText(e));void reload()}}finally{if(alive.current)setBusy(false)}}
 function startSnippet(){if(!catalog)return;setDraftRevision(catalog.revision);setSelected(null);setDeleteConfirm(null);setDraft({kind:'snippet',old:null,name:'',body:'',folderId:folder,nonSecret:false})}
 function editSnippet(){if(selected){setDraftRevision(selected.revision);setDraft({kind:'snippet',old:selected,name:selected.name,body:selected.body,folderId:selected.folderId,nonSecret:false})}}
 function startFolder(old:Folder|null){if(!catalog)return;setDraftRevision(catalog.revision);setSelected(null);setDeleteConfirm(null);setDraft({kind:'folder',old,name:old?.name??'',parentId:old?old.parentId:folder})}
 async function apply(action:Record<string,unknown>,expectedRevision:number){if(!catalog||busy)return false;setBusy(true);setError('');seq.current++;try{const value=await invoke<Catalog>('snippet_apply',{req:{expectedRevision,confirmed:true,action}});if(alive.current){accept(value);if(draft){let id=draft.kind==='snippet'?draft.folderId:draft.parentId;setCollapsed(old=>{const next=new Set(old);if(!id)next.delete('unfiled');for(let i=0;id&&i<4;i++){next.delete(id);id=value.folders.find(f=>f.id===id)?.parentId??null}return next})}setDraft(null);setSelected(null);setDeleteConfirm(null);await reload(current.current.search)}return true}catch(e){if(alive.current){setError(errorText(e));setDraft(null);setSelected(null);setDeleteConfirm(null);await reload(current.current.search)}return false}finally{if(alive.current)setBusy(false)}}
 async function save(){if(!draft||!catalog)return;if(draft.kind==='snippet'){if(!draft.nonSecret)return;const a={name:draft.name,folderId:draft.folderId,body:draft.body,confirmedNonSecret:true};await apply(draft.old?{kind:'updateSnippet',id:draft.old.id,generation:draft.old.generation,...a}:{kind:'createSnippet',...a},draftRevision);return}
   if(!draft.old){await apply({kind:'createFolder',name:draft.name,parentId:draft.parentId},draftRevision);return}
   if(draft.name!==draft.old.name&&draft.parentId!==draft.old.parentId){setError('이름과 위치는 각각 저장하세요.');return}
   if(draft.parentId!==draft.old.parentId)await apply({kind:'moveFolder',id:draft.old.id,generation:draft.old.generation,parentId:draft.parentId},draftRevision);
   else if(draft.name!==draft.old.name)await apply({kind:'renameFolder',id:draft.old.id,generation:draft.old.generation,name:draft.name},draftRevision);
   else setDraft(null)
 }
 async function compose(){if(!selected||!catalog||busy||draft||deleteConfirm||!validComposeText(selected.body))return;setBusy(true);setError('');try{const fresh=await invoke<Read>('snippet_read',{req:{expectedRevision:selected.revision,id:selected.id,generation:selected.generation}});if(alive.current)onCompose(fresh)}catch(e){if(alive.current){setError(errorText(e));setSelected(null);void reload()}}finally{if(alive.current)setBusy(false)}}
 function toggle(id:string){setCollapsed(old=>{const next=new Set(old);if(next.has(id))next.delete(id);else next.add(id);return next});}
 function renderRow(row:Row){return <button type="button" key={row.id} className={'snippet-row '+(selected?.id===row.id?'selected':'')} aria-pressed={selected?.id===row.id} disabled={busy||!!deleteConfirm} title={row.name} onClick={()=>{setFolder(row.folderId);void read(row)}}><b>{row.name}</b></button>}
 function renderFolder(f:Folder,depth=0,seen=new Set<string>()):ReactNode{
   if(depth>4||seen.has(f.id))return null;
   const visited=new Set(seen);visited.add(f.id);
   const children=catalog?.folders.filter(x=>x.parentId===f.id)??[];
   const rows=catalog?.snippets.filter(r=>r.folderId===f.id)??[];
   const isOpen=!collapsed.has(f.id)||!!search.trim();
   return <section key={f.id} className="snippet-tree-node" data-snippet-group={f.name}>
    <header className={'snippet-tree-header '+(folder===f.id?'selected':'')}><button type="button" className="snippet-tree-toggle" aria-expanded={isOpen} disabled={busy||!!deleteConfirm} title={f.name} onClick={()=>{setFolder(f.id);toggle(f.id)}}><span className={'snippet-chevron '+(isOpen?'open':'')} aria-hidden="true">›</span><b>{f.name}</b><small>{rows.length}</small></button><button type="button" className="icon" title="폴더 수정" aria-label={f.name+' 폴더 수정'} disabled={busy||!!deleteConfirm} onClick={()=>startFolder(f)}><SnippetIcon name="edit"/></button><button type="button" className="icon" title="폴더 삭제" aria-label={f.name+' 폴더 삭제'} disabled={busy||!!deleteConfirm} onClick={()=>{if(!catalog)return;setSelected(null);setDeleteConfirm({revision:catalog.revision,kind:'folder',id:f.id,generation:f.generation})}}><SnippetIcon name="delete"/></button></header>
    {isOpen&&<div className="snippet-tree-children">{rows.map(renderRow)}{children.map(c=>renderFolder(c,depth+1,visited))}</div>}
   </section>
 }
 const rootFolders=catalog?.folders.filter(f=>f.parentId===null)??[];
 const unfiled=catalog?.snippets.filter(r=>r.folderId===null)??[];
 const unfiledOpen=!collapsed.has('unfiled')||!!search.trim(); const blocked=!!draft||busy||!!deleteConfirm||!catalog;

 return <UtilityModal kind="snippet" overlayClass="snippet-overlay" panelClass="snippet-panel" title="명령어" busy={busy} critical={!!deleteConfirm} onClose={onClose}>
 <div className="snippet-target"><b>{target.title}</b><span>{target.endpoint} · SSH</span></div>
 <div className="snippet-toolbar" role="toolbar" aria-label="명령어 도구">
   <label className="snippet-search-wrap"><SnippetIcon name="search"/><input className="snippet-search" aria-label="명령어 검색" placeholder="검색" maxLength={80} value={search} disabled={!!draft||busy||!!deleteConfirm} onChange={e=>{setSearch(e.target.value);setSelected(null);setDeleteConfirm(null)}}/></label>
   <button type="button" className="icon snippet-new-folder" title="폴더 추가" aria-label="폴더 추가" disabled={blocked} onClick={()=>startFolder(null)}><SnippetIcon name="folder"/></button>
   <button type="button" className="primary snippet-new" title="새 명령어" aria-label="새 명령어" disabled={blocked} onClick={startSnippet}><SnippetIcon name="plus"/><span>추가</span></button>
 </div>
 {draft?<div className="snippet-editor-layout">
   <div className="snippet-edit">
   {draft.kind==='snippet'?<><div className="snippet-edit-meta"><label>명칭<input className="snippet-name" maxLength={80} value={draft.name} onChange={e=>setDraft({...draft,name:e.target.value})}/></label><label>폴더<select value={draft.folderId??''} onChange={e=>setDraft({...draft,folderId:e.target.value||null})}>{folderOptions()}</select></label></div><label className="snippet-content-label">명령어<textarea className="snippet-body" spellCheck={false} autoComplete="off" maxLength={4096} value={draft.body} onChange={e=>setDraft({...draft,body:e.target.value,nonSecret:false})}/></label><label className="check"><input className="snippet-nonsecret" type="checkbox" checked={draft.nonSecret} onChange={e=>setDraft({...draft,nonSecret:e.target.checked})}/>비밀정보 없음 · 로컬 평문 저장</label></>:<><label>폴더 명칭<input className="snippet-folder-name" maxLength={80} value={draft.name} onChange={e=>setDraft({...draft,name:e.target.value})}/></label><label>상위 폴더<select className="snippet-folder-parent" value={draft.parentId??''} onChange={e=>setDraft({...draft,parentId:e.target.value||null})}>{folderOptions()}</select></label></>}
   </div><div className="snippet-editor-actions"><button type="button" className="light-btn" disabled={busy} onClick={()=>setDraft(null)}>취소</button><button type="button" className="primary snippet-save" disabled={!catalog||busy||!draft.name.trim()||draft.kind==='snippet'&&(!draft.body||!draft.nonSecret)} onClick={()=>void save()}>저장</button></div>
 </div>:<div className="snippet-work-area">
   <div className="snippet-list" aria-label="명령어 목록">
    {rootFolders.map(f=>renderFolder(f))}
    {unfiled.length>0&&<section className="snippet-tree-node" data-snippet-group="Custom"><header className="snippet-tree-header"><button type="button" className="snippet-tree-toggle" aria-expanded={unfiledOpen} disabled={busy||!!deleteConfirm} onClick={()=>{setFolder(null);toggle('unfiled')}}><span className={'snippet-chevron '+(unfiledOpen?'open':'')} aria-hidden="true">›</span><b>미분류</b><small>{unfiled.length}</small></button></header>{unfiledOpen&&<div className="snippet-tree-children">{unfiled.map(renderRow)}</div>}</section>}
    {catalog&&!catalog.snippets.length&&<span className="muted snippet-empty">명령어 없음</span>}{!catalog&&!error&&<span className="muted snippet-empty">불러오는 중</span>}   </div>
   <section className="snippet-detail" aria-label="명령어 상세">
   {deleteConfirm?<div role="alertdialog" className="profile-delete-review snippet-delete-review"><p>{deleteConfirm.kind==='snippet'?'선택한 명령어을 삭제할까요?':'빈 폴더를 삭제할까요?'}</p><div className="snippet-editor-actions"><button type="button" className="light-btn" onClick={()=>setDeleteConfirm(null)} disabled={busy}>취소</button><button type="button" className="primary snippet-delete-confirm" disabled={busy} onClick={()=>void apply({kind:deleteConfirm.kind==='snippet'?'deleteSnippet':'deleteFolder',id:deleteConfirm.id,generation:deleteConfirm.generation},deleteConfirm.revision)}>삭제</button></div></div>:selected?<div className="snippet-preview"><header><div><b>{selected.name}</b><small>{path(selected.folderId)}</small></div><button type="button" className="icon snippet-edit-button" title="편집" aria-label="편집" disabled={busy} onClick={editSnippet}><SnippetIcon name="edit"/></button><button type="button" className="icon snippet-delete" title="삭제" aria-label="삭제" disabled={busy} onClick={()=>setDeleteConfirm({revision:selected.revision,kind:'snippet',id:selected.id,generation:selected.generation})}><SnippetIcon name="delete"/></button></header><pre tabIndex={0} aria-label="명령어">{selected.body}</pre><div className="snippet-preview-actions"><button type="button" className="primary snippet-compose" disabled={busy||!validComposeText(selected.body)} title={validComposeText(selected.body)?"현재 SSH 세션에 입력 (실행하지 않음)":"한 줄 명령어만 입력할 수 있습니다"} onClick={()=>void compose()}><SnippetIcon name="input"/> 입력</button></div></div>:<div className="snippet-detail-empty">명령어 선택</div>}
   </section>
 </div>}
 {error&&<p className="manager-error" role="alert">{error}</p>}
 </UtilityModal>
}
