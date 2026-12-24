import React from 'react';
import type {SshSettings} from './types';
import {defaultSshSettings} from './types';
export function readSshSettings(data:FormData,previous:SshSettings=defaultSshSettings,locked=false):SshSettings{
    if(locked)return {...previous};
    return {term:String(data.get('ssh_term')||previous.term),
        connectTimeoutSeconds:Number(data.get('ssh_connect_timeout')??previous.connectTimeoutSeconds),
        keepaliveSeconds:Number(data.get('ssh_keepalive')??previous.keepaliveSeconds),
        idleTimeoutSeconds:Number(data.get('ssh_idle_timeout')??previous.idleTimeoutSeconds),
        algorithmPolicy:String(data.get('ssh_algorithm_policy')||previous.algorithmPolicy)};
}
export function sameSshSettings(a?:SshSettings,b?:SshSettings){
    const x=a||defaultSshSettings,y=b||defaultSshSettings;
    return x.term===y.term&&x.connectTimeoutSeconds===y.connectTimeoutSeconds&&x.keepaliveSeconds===y.keepaliveSeconds&&x.idleTimeoutSeconds===y.idleTimeoutSeconds&&x.algorithmPolicy===y.algorithmPolicy;
}
export default function SshSettingsFields({value=defaultSshSettings,locked=false}:{value?:SshSettings;locked?:boolean}){
    return <details className="ssh-settings"><summary>SSH 설정</summary>
        <fieldset disabled={locked} aria-label="SSH 설정">
            <div className="settings-pair"><label>TERM<select name="ssh_term" defaultValue={value.term}>
                {['xterm-256color','xterm','vt100','vt220','linux'].map(t=><option key={t} value={t}>{t}</option>)}
            </select></label><label>연결 시간 제한 (초)<input name="ssh_connect_timeout" type="number" min={3} max={120} defaultValue={value.connectTimeoutSeconds} required/></label></div>
            <div className="settings-pair"><label>Keepalive (초, 0=끔)<input name="ssh_keepalive" type="number" min={0} max={300} defaultValue={value.keepaliveSeconds} required/></label>
            <label>유휴 종료 (초, 0=끔)<input name="ssh_idle_timeout" type="number" min={0} max={3600} defaultValue={value.idleTimeoutSeconds} required/></label></div>
            <label>알고리즘 정책<select name="ssh_algorithm_policy" defaultValue={value.algorithmPolicy}>
                <option value="modern" title="기본 보안 알고리즘에서 자동 협상 · RSA/SHA-1 제외">자동 협상 (권장)</option><option value="curve25519-ed25519-aead">Curve25519 · Ed25519 · AEAD</option>
                <option value="curve25519-ed25519-ctr-sha2">Curve25519 · Ed25519 · CTR/SHA2</option>
            </select></label>
        </fieldset>
    </details>
}