import {useState} from 'react';
import type {Catalog,OrgAction} from './profileCatalog';
import {defaultSshSettings,errorText} from './types';
import SshSettingsFields,{readSshSettings} from './SshSettingsFields';
export default function ConnectionDefaultsPanel({catalog,busy,onApply}:{catalog:Catalog;busy:boolean;onApply:(a:OrgAction,r?:number)=>Promise<void>}){
 const [reset,setReset]=useState(false),[revision,setRevision]=useState(catalog.revision),[err,setErr]=useState(''),[saved,setSaved]=useState(false);
 return <form className="scope-settings-form global-connection-defaults" key={revision} onSubmit={async e=>{e.preventDefault();setErr('');setSaved(false);try{await onApply({kind:'setConnectionDefaults',folderId:null,settings:reset?null:readSshSettings(new FormData(e.currentTarget),catalog.globalSettings.settings)},revision);setSaved(true)}catch(e){setErr(errorText(e))}}}>
 <h2>전역 연결 설정</h2><p className="muted">새 연결에만 적용됩니다.</p>
 {catalog.revision!==revision&&<button type="button" className="light-btn" onClick={()=>{setRevision(catalog.revision);setReset(false);setSaved(false);setErr('')}}>최신 설정 불러오기</button>}
 <label className="check"><input type="checkbox" className="scope-reset" checked={reset} onChange={e=>{setReset(e.target.checked);setSaved(false)}}/>기본값으로 복원</label>
 <SshSettingsFields key={String(reset)+revision} value={reset?defaultSshSettings:catalog.globalSettings.settings} locked={reset}/>
 <button className="primary" disabled={busy||catalog.revision!==revision}>저장</button>{saved&&<p role="status">저장했습니다.</p>}{err&&<p role="alert">{err}</p>}
 </form>
}
