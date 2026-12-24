export type Challenge={host:string;port:number;algorithm:string;fingerprint:string;approvalId:string};
export type View={kind:'connecting'|'active'|'approval'|'failed'|'closed';detail:string;challenge:Challenge|null;failureCode?:string|null};
export type SshSettings={term:string;connectTimeoutSeconds:number;keepaliveSeconds:number;idleTimeoutSeconds:number;algorithmPolicy:string};
export const defaultSshSettings:SshSettings={term:'xterm-256color',connectTimeoutSeconds:15,keepaliveSeconds:20,idleTimeoutSeconds:0,algorithmPolicy:'modern'};
export type SerialSettings={baud:number;dataBits:number;parity:string;stopBits:number;flow:string;lineEnding:string;localEcho:boolean};
export type SavedSerial={id:string;name:string;mode:'mock'|'physical';fixture:string|null;generation:string;settings:SerialSettings};
export type SavedSftp={host:string;port:number;username:string;generation:string};
export type TerminalControls={lineHeight:number|null;cursorStyle:'block'|'bar'|'underline'|null;cursorBlink:boolean|null;bellMode?:'visual'|'off'|null};
export type ProfileTerminalAppearance={fontSize:number|null;palette:'slate'|'paper'|null;controls?:TerminalControls|null};
export type CapturedTerminalAppearance={fontSize:number;palette:Record<string,string>|null;lineHeight:number;cursorStyle:'block'|'bar'|'underline';cursorBlink:boolean;visualBell?:boolean};
export type Profile={id?:string;name:string;host:string;port:number;username:string;settings?:SshSettings;settingsSource?:string;sftp?:SavedSftp|null;terminalAppearance?:ProfileTerminalAppearance;credentialState?:"none"|"ready"|"pending"|"cleanup_pending"|"delete_pending"};
export type AuthMethod='password'|'encrypted-key'|'keyboard-interactive';
export type Tab={id:string;profile:Profile;state:View;authMethod?:AuthMethod;provider?:boolean;recording?:boolean;origin?:"primary"|"clone"|"reconnect";intent?:"clone"|"reconnect";source?:string;cloneRoot?:string;cloneIndex?:number;cloneBase?:string;terminalAppearance?:CapturedTerminalAppearance};
export type Pull={state:View;sequence:number|null;bytes:number[];eof:boolean;owned:boolean;blocked:boolean;recording:boolean;font_size:number;appearance_revision:number};
export function errorText(e:unknown){return typeof e==='string'?e:'명령을 완료하지 못했습니다.'}
export function stateEqual(a:View,b:View){return a.kind===b.kind&&a.detail===b.detail&&a.challenge?.approvalId===b.challenge?.approvalId&&a.failureCode===b.failureCode}
export const sleep=(ms:number)=>new Promise<void>(r=>setTimeout(r,ms));