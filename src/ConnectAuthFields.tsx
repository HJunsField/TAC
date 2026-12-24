import React,{useState} from 'react';
import type {AuthMethod} from './types';
export default function ConnectAuthFields({initial='password',keySupported,keyboardSupported,providerSupported,fixtureMode,savedCredential=false,username}:{username:React.ReactNode;initial?:AuthMethod;keySupported:boolean;keyboardSupported:boolean;providerSupported:boolean;fixtureMode:boolean;savedCredential?:boolean}){
    const [method,setMethod]=useState<AuthMethod>(initial),[useSaved,setUseSaved]=useState(false);
    return <section className="auth-fields">
        {(keySupported||keyboardSupported)&&<label>인증 방식<select name="auth_method" value={method} onChange={e=>{setMethod(e.target.value as AuthMethod);setUseSaved(false)}}>
            <option value="password">비밀번호</option>
            {keySupported&&<option value="encrypted-key">암호화된 OpenSSH 키{fixtureMode?" (테스트)":""}</option>}
            {keyboardSupported&&<option value="keyboard-interactive">Keyboard-interactive{fixtureMode?" (테스트)":""}</option>}
        </select></label>}
        <div className="pair quick-user-password">{username}{method==='password'&&<label>{fixtureMode?"테스트 암호":"비밀번호"}<input key={String(useSaved)} name="password" type="password" required={!useSaved} disabled={useSaved} maxLength={4096} autoComplete="off" title={import.meta.env.VITE_TAC_REVIEW==='1'?'검토용: 클릭으로 예시 입력, 실제 저장 안 함':undefined} onClick={e=>{if(import.meta.env.VITE_TAC_REVIEW==='1'&&!e.currentTarget.value)e.currentTarget.value='tac-generated-example-v78'}}/></label>}</div>{method==='password'?<>
            {savedCredential&&<label className="check"><input type="checkbox" className="use-saved-credential" name="use_saved_credential" checked={useSaved} onChange={e=>setUseSaved(e.target.checked)}/>저장된 자격 증명 사용</label>}
            
            {providerSupported&&<label className="check"><input type="checkbox" name="credential_provider"/>Windows 테스트 자격 증명 공급자 (일시 사용)</label>}
        </>:method==="encrypted-key"?<>
            <label>암호화된 개인 키<input name="encrypted_key_file" type="file" required autoComplete="off"/></label>
            <label>키 암호 (Passphrase)<input name="key_passphrase" type="password" required maxLength={4096} autoComplete="off"/></label>
        </>:<><p className="notice interactive-notice">연결 후 서버 인증 메시지에 답변하세요.</p></>}
    </section>
}