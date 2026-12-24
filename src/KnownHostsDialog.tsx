import {useEffect,useRef,useState} from 'react';
import {invoke} from '@tauri-apps/api/core';
import {errorText} from './types';
import {type Pin,type Listing,type ImportReview,type DeleteReview,MAX_FILE_BYTES,PAGE_SIZE,pinIdentity,filteredPins,selectedForImport} from './knownHostsTypes';
import './knownHosts.css';

type Review={kind:'import';value:ImportReview}|{kind:'delete';value:DeleteReview};
export default function KnownHostsDialog({onClose}:{onClose:()=>void}){
    const [listing,setListing]=useState<Listing|null>(null),[query,setQuery]=useState(''),[page,setPage]=useState(0),[chosen,setChosen]=useState<string|null>(null);
    const [review,setReview]=useState<Review|null>(null),[choices,setChoices]=useState<Record<string,string>>({}),[typed,setTyped]=useState(''),[confirmed,setConfirmed]=useState(false);
    const [busy,setBusy]=useState(false),[notice,setNotice]=useState(''),[error,setError]=useState('');
    const root=useRef<HTMLDivElement>(null),file=useRef<HTMLInputElement>(null),token=useRef<string|null>(null),alive=useRef(true),inFlight=useRef(false);
    const requestId=useRef(0);
    function freshRequest(){setError('');setNotice('');setBusy(true);return ++requestId.current}
    function valid(id:number){return alive.current&&id===requestId.current}
    async function load(){
        const id=freshRequest();
        try{const data=await invoke<Listing>('known_hosts_list');if(valid(id)){setListing(data);setChosen(null);setPage(0)}}
        catch(e){if(valid(id))setError(errorText(e))}
        finally{if(valid(id))setBusy(false)}
    }
    useEffect(()=>{
        alive.current=true;
        const previous=document.activeElement as HTMLElement|null;
        root.current?.focus();void load();
        return ()=>{alive.current=false;requestId.current++;const outstanding=token.current;token.current=null;if(outstanding)void invoke('known_hosts_discard',{token:outstanding}).catch(()=>{});requestAnimationFrame(()=>previous?.focus())}
    },[]);
    function resetReview(){setReview(null);setChoices({});setTyped('');setConfirmed(false);setPage(0)}
    async function discard(){
        if(inFlight.current)return;
        const outstanding=token.current;token.current=null;resetReview();
        if(outstanding)try{await invoke('known_hosts_discard',{token:outstanding})}catch(e){if(alive.current)setError(errorText(e))}
    }
    function close(){if(!busy&&!inFlight.current)onClose()}
    const entries=filteredPins(listing?.entries||[],query);
    const selected=listing?.entries.find(p=>pinIdentity(p)===chosen);
    async function prepareDelete(){
        if(!selected||!listing?.canMutate||inFlight.current)return;
        inFlight.current=true;const id=freshRequest();
        try{const v=await invoke<DeleteReview>('known_hosts_prepare_delete',{selection:{host:selected.host,port:selected.port,fingerprint:selected.fingerprint}});
            if(!valid(id)){void invoke('known_hosts_discard',{token:v.token}).catch(()=>{});return}
            token.current=v.token;setReview({kind:'delete',value:v});setConfirmed(false);setTyped('');
        }catch(e){if(valid(id))setError(errorText(e))}
        finally{inFlight.current=false;if(valid(id))setBusy(false)}
    }
    async function previewImport(picked:File|undefined){
        // Only explicitly selected file bytes. Never obtain or send a path.
        if(!picked||inFlight.current)return;
        if(picked.size===0||picked.size>MAX_FILE_BYTES){setError('1MiB 이하의 공개 known_hosts 파일을 선택하세요.');return}
        if(!listing?.canMutate)return;
        inFlight.current=true;const id=freshRequest();
        try{
            const bytes=new Uint8Array(await picked.arrayBuffer());
            if(bytes.length!==picked.size||bytes.length>MAX_FILE_BYTES)throw Error('선택 파일 크기를 확인할 수 없습니다.');
            if(!valid(id))return;
            const v=await invoke<ImportReview>('known_hosts_preview',{bytes:Array.from(bytes)});
            if(!valid(id)){void invoke('known_hosts_discard',{token:v.token}).catch(()=>{});return}
            token.current=v.token;setReview({kind:'import',value:v});setChoices({});setConfirmed(false);setPage(0);
        }catch(e){if(valid(id))setError(errorText(e))}
        finally{inFlight.current=false;if(valid(id))setBusy(false)}
    }
    async function commit(){
        if(!review||!confirmed||inFlight.current)return;
        const pending=review.value.token;
        const selection=review.kind==='import'?selectedForImport(review.value.rows,choices):null;
        if(review.kind==='delete'&&typed!==review.value.pin.fingerprint||review.kind==='import'&&!selection)return;
        inFlight.current=true;const id=freshRequest();
        try{
            if(review.kind==='delete')await invoke('known_hosts_delete',{token:pending,typedFingerprint:typed,confirmed:true});
            else await invoke<number>('known_hosts_import',{token:pending,selected:selection,confirmed:true});
            if(!valid(id))return;
            token.current=null;resetReview();await load();if(alive.current)setNotice(review.kind==='delete'?'저장된 지문을 제거했습니다. 다음 연결에서 최초 호스트 키 확인이 필요합니다.':'선택한 공개 키만 가져왔습니다.');
        }catch(e){
            if(valid(id)){token.current=null;resetReview();setError(errorText(e));void invoke('known_hosts_discard',{token:pending}).catch(()=>{})}
        }finally{inFlight.current=false;if(valid(id))setBusy(false)}
    }
    const itemCount=review?.kind==='import'?review.value.rows.length:entries.length;
    const pages=Math.max(1,Math.ceil(itemCount/PAGE_SIZE));
    const panelPage=Math.min(page,pages-1),start=panelPage*PAGE_SIZE;
    const pagination=(pages>1)&&<div className="kh-pages"><button disabled={busy||panelPage===0} onClick={()=>setPage(panelPage-1)}>이전</button><span>{panelPage+1} / {pages}</span><button disabled={busy||panelPage+1===pages} onClick={()=>setPage(panelPage+1)}>다음</button></div>;
    const canCommit=review?.kind==='delete'?typed===review.value.pin.fingerprint:review?.kind==='import'?!!selectedForImport(review.value.rows,choices):false;
    return <div className="modal known-hosts-overlay"><div className="known-hosts-panel" ref={root} tabIndex={-1} role="dialog" aria-modal="true" aria-labelledby="kh-title" onKeyDown={event=>{
        if(event.key==='Escape'){event.preventDefault();event.stopPropagation();if(!busy){if(review)void discard();else close()}}
        if(event.key==='Tab'){const items=Array.from(root.current?.querySelectorAll<HTMLElement>('button:not([disabled]),input:not([disabled]):not([type=hidden]),[tabindex="0"]')||[]).filter(el=>el.getClientRects().length>0);
          if(items.length&&(event.shiftKey&&document.activeElement===items[0]||!event.shiftKey&&document.activeElement===items.at(-1))){event.preventDefault();(event.shiftKey?items.at(-1):items[0])?.focus()}}
    }}>
        <header className="modal-head"><div><small className="muted">환경 설정 · 보안·데이터</small><h2 id="kh-title">호스트 키 관리</h2></div><button className="icon" title="닫기" aria-label="닫기" disabled={busy} onClick={close}>×</button></header>
        {error&&<p role="alert" className="kh-error">{error}</p>}{notice&&<p role="status">{notice}</p>}
        {!review&&<>
        <div className="kh-toolbar"><input type="search" aria-label="호스트 키 검색" placeholder="주소, 포트, 알고리즘, 지문" value={query} onChange={e=>{setQuery(e.target.value);setPage(0);setChosen(null)}}/><button className="light-btn" disabled={busy} onClick={()=>void load()}>새로고침</button>
          <button className="light-btn" disabled={busy||!listing?.canMutate} onClick={()=>file.current?.click()}>known_hosts 가져오기</button>
          <input ref={file} type="file" style={{display:'none'}} onChange={e=>{const picked=e.target.files?.[0];e.target.value='';void previewImport(picked)}}/>
        </div>
        {listing?.capped&&<p role="status">최근 저장소 목록은 최대 1,000개까지 표시합니다. 대량 가져오기는 제한됩니다.</p>}
        {listing&&!listing.canMutate&&<p className="kh-boundary">키 변경 전 모든 SSH 탭을 종료·닫고 SFTP 연결·전송을 정리하세요. 조회는 가능합니다.</p>}
        <div className="kh-scroll"><table><thead><tr><th scope="col">선택</th><th scope="col">호스트 : 포트</th><th scope="col">알고리즘</th><th scope="col">SHA-256 지문</th></tr></thead><tbody>
          {entries.slice(start,start+PAGE_SIZE).map(pin=><tr key={pinIdentity(pin)} className={chosen===pinIdentity(pin)?'kh-selected':''}><td><input type="radio" name="kh-selected" aria-label={pin.host+':'+pin.port+' 선택'} checked={chosen===pinIdentity(pin)} onChange={()=>setChosen(pinIdentity(pin))}/></td><td>{pin.host}:{pin.port}</td><td>{pin.algorithm}</td><td className="kh-fp">{pin.fingerprint}</td></tr>)}
          {!entries.length&&<tr><td colSpan={4}>{busy?'불러오는 중…':'저장된 호스트 키가 없습니다.'}</td></tr>}
        </tbody></table></div>{pagination}
        <div className="kh-actions"><button className="light-btn" disabled={busy||!selected||!listing?.canMutate} onClick={()=>void prepareDelete()}>선택 키 제거</button></div>
        </>}
        {review?.kind==='delete'&&<section className="kh-review"><h3>선택 키 제거</h3><p>{review.value.pin.host}:{review.value.pin.port} · {review.value.pin.algorithm}</p><code>{review.value.pin.fingerprint}</code>
          <p>저장된 키를 제거합니다. 변경된 키를 자동 승인하지 않으며, 다음 연결에서 별도 지문 확인이 필요합니다.</p>
          <label>기존 지문을 정확하게 입력<input value={typed} onChange={e=>setTyped(e.target.value)} maxLength={100} autoComplete="off" spellCheck={false}/></label>
        </section>}
        {review?.kind==='import'&&<><section className="kh-review"><h3>가져오기 미리보기</h3><p>파일의 공개 호스트 키를 별도 신뢰 가능한 경로에서 검증하세요. 선택하지 않은 항목은 변경되지 않습니다. 정확한 중복: {review.value.exactDuplicates}</p></section>
          <div className="kh-scroll"><table><thead><tr><th scope="col">선택</th><th scope="col">대상</th><th scope="col">지문 및 상태</th></tr></thead><tbody>
          {review.value.rows.slice(start,start+PAGE_SIZE).map(row=>{const checked=Object.prototype.hasOwnProperty.call(choices,row.id);return <tr key={row.id} className={checked?'kh-selected':''}><td><input type="checkbox" disabled={busy} aria-label={row.pin.host+':'+row.pin.port+' 가져오기'} checked={checked} onChange={e=>{setChoices(old=>{const copy={...old};if(e.target.checked)copy[row.id]='';else delete copy[row.id];return copy});setConfirmed(false)}}/></td>
             <td>{row.pin.host}:{row.pin.port}<br/>{row.pin.algorithm}</td><td className="kh-fp"><b>{row.status==='new'?'새 키':row.status==='same'?'기존 동일 키':'기존 키 교체'}</b><br/>{row.pin.fingerprint}
             {row.status==='replace'&&<><br/><span className="kh-boundary">기존 지문: {row.previousFingerprint}</span>{checked&&<label>별도 확인한 기존 지문 입력<input value={choices[row.id]||''} maxLength={100} onChange={e=>{setChoices(old=>({...old,[row.id]:e.target.value}));setConfirmed(false)}} autoComplete="off" spellCheck={false}/></label>}</>}
             </td></tr>})}
          </tbody></table></div>{pagination}<p>{Object.keys(choices).length}개 선택됨</p>
        </>}
        {review&&<div className="kh-confirm"><label><input type="checkbox" checked={confirmed} onChange={e=>setConfirmed(e.target.checked)} disabled={busy}/> {review.kind==='delete'?'선택된 저장 키 제거를 확인했습니다.':'별도 신뢰 경로에서 선택한 공개 지문을 확인했습니다.'}</label><div className="kh-actions"><button className="light-btn" disabled={busy} onClick={()=>void discard()}>취소</button><button className="primary" disabled={busy||!confirmed||!canCommit} onClick={()=>void commit()}>{review.kind==='delete'?'제거 확인':'선택 키 가져오기'}</button></div></div>}
    </div></div>
}
