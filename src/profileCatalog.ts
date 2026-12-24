
import type {Profile,SshSettings,SavedSerial,SerialSettings} from './types';
import {defaultSshSettings} from './types.ts';
import {recentOrder,type RecentRow} from './profileRecent.ts';
export type ProfileColor='slate'|'blue'|'amber'|'violet'|'rose';
export const profileColorLabels:Record<ProfileColor,string>={slate:'회색',blue:'파랑',amber:'황색',violet:'보라',rose:'분홍'};
export type Effective={settings:SshSettings;source:string};
export type Folder={id:string;parentId:string|null;name:string;position:number};
export type Metadata={profileId:string;folderId:string|null;favorite:boolean;position:number;tags:string[];note?:string;color?:ProfileColor|null};
export type Catalog={revision:number;profiles:Profile[];folders:Folder[];entries:Metadata[];globalSettings:Effective;folderSettings:{folderId:string;effective:Effective}[];recentRevision?:number;recent?:RecentRow[];serialProfiles?:SavedSerial[]};
export type OrgAction=
 |{kind:'createFolder';name:string;parentId:string|null}|{kind:'renameFolder';folderId:string;name:string}|{kind:'moveFolder';folderId:string;parentId:string|null}|{kind:'deleteFolder';folderId:string}|{kind:'reorderFolders';parentId:string|null;ids:string[]}|{kind:'moveProfiles';profileIds:string[];folderId:string|null}|{kind:'reorderProfiles';folderId:string|null;ids:string[]}|{kind:'setFavorite';profileId:string;favorite:boolean}|{kind:'setTags';profileId:string;tags:string[]}|{kind:'setAnnotation';profileId:string;note:string;color:ProfileColor|null}|{kind:'setConnectionDefaults';folderId:string|null;settings:SshSettings|null}|{kind:'duplicateProfile';sourceProfileId:string;name:string;host:string;port:number;username:string}|{kind:'setSftp';profileId:string;settings:{host:string;port:number;username:string}|null}|{kind:'saveSerial';profile:{id:string|null;generation:string|null;name:string;mode:'mock'|'physical';fixture:string|null;settings:SerialSettings}}|{kind:'deleteSerial';profileId:string;generation:string};
export const emptyCatalog:Catalog={revision:0,profiles:[],folders:[],entries:[],globalSettings:{settings:defaultSshSettings,source:'builtin'},folderSettings:[],recentRevision:0,recent:[],serialProfiles:[]};
export const ROOT='root';export type FilterFolder=string|null; // null=all; root=ungrouped
export function folderPath(folders:Folder[],id:string|null){if(!id)return '미분류';const labels:string[]=[],seen=new Set<string>();let f=folders.find(x=>x.id===id);while(f&&!seen.has(f.id)&&labels.length<8){seen.add(f.id);labels.unshift(f.name);f=folders.find(x=>x.id===f!.parentId)}return labels.join(' / ')||'미분류'}
export function orderedFolders(folders:Folder[]){const out:{folder:Folder;depth:number}[]=[],seen=new Set<string>();const visit=(parentId:string|null,depth:number)=>{if(depth>=8)return;for(const f of folders.filter(f=>f.parentId===parentId).sort((a,b)=>a.position-b.position||a.id.localeCompare(b.id))){if(seen.has(f.id))continue;seen.add(f.id);out.push({folder:f,depth});visit(f.id,depth+1)}};visit(null,0);return out}
export function descendantIds(folders:Folder[],id:string){const ids=new Set([id]);for(let pass=0;pass<8;pass++){for(const f of folders)if(f.parentId&&ids.has(f.parentId))ids.add(f.id)}return ids}
export const metaOf=(c:Catalog,id?:string)=>c.entries.find(x=>x.profileId===id);
export function filteredProfiles(c:Catalog,query:string,folder:FilterFolder,favorites:boolean,recentFirst=false){
 const recent=recentOrder(c.recent);
 const words=query.trim().toLocaleLowerCase().split(/\s+/).filter(Boolean),scope=folder&&folder!==ROOT?descendantIds(c.folders,folder):null;
 const rank=new Map(orderedFolders(c.folders).map((v,i)=>[v.folder.id,i+1]));
 return c.profiles.filter(p=>{const m=metaOf(c,p.id);if(favorites&&!m?.favorite)return false;if(folder===ROOT&&m?.folderId)return false;if(scope&&(!m?.folderId||!scope.has(m.folderId)))return false;
 const text=[p.name,p.host,p.username,String(p.port),'SSH',p.username+'@'+p.host+':'+p.port,...(p.sftp?['SFTP',p.sftp.host,String(p.sftp.port),p.sftp.username]:[]),folderPath(c.folders,m?.folderId??null),...(m?.tags??[])].join(' ').toLocaleLowerCase();
 return words.every(w=>text.includes(w))}).sort((a,b)=>{const x=metaOf(c,a.id),y=metaOf(c,b.id);return (recentFirst?(recent.get(b.id??'')??0)-(recent.get(a.id??'')??0):0)||(rank.get(x?.folderId??'')??0)-(rank.get(y?.folderId??'')??0)||(x?.position??0)-(y?.position??0)||String(a.id).localeCompare(String(b.id))})
}

export function filteredSerialProfiles(c:Catalog,query:string,folder:FilterFolder,favorites:boolean){if(favorites||(folder!==null&&folder!==ROOT))return [];const words=query.trim().toLocaleLowerCase().split(/\s+/).filter(Boolean);return (c.serialProfiles??[]).filter(p=>words.every(w=>[p.name,'Serial',p.mode,p.fixture??'',String(p.settings.baud),p.settings.parity,p.settings.flow,p.settings.lineEnding].join(' ').toLocaleLowerCase().includes(w)))}
export function scopeEffective(c:Catalog,id:string|null):Effective{return (id?c.folderSettings.find(x=>x.folderId===id)?.effective:null)??c.globalSettings??{settings:defaultSshSettings,source:'builtin'}}
export function inheritedProfile(c:Catalog,id?:string){return scopeEffective(c,metaOf(c,id)?.folderId??null)}
export function sourceLabel(c:Catalog,source?:string){return source==='profile'?'이 프로필':source==='global'?'전역 기본값':!source||source==='builtin'?'제품 기본값':folderPath(c.folders,source)}
export type ReviewedFolderProfile={id:string;name:string;host:string;port:number;username:string;canDelete:boolean;credentialState:string;settingsBefore:SshSettings;settingsAfter:SshSettings;sourceBefore:string;sourceAfter:string};
export type FolderReview={expectedRevision:number;folderId:string;folderIds:string[];profileIds:string[];destinationFolderId:string|null;destinationName:string;profiles:ReviewedFolderProfile[];canApply:boolean;blockedReason:string|null};
export type ReviewedFolderDelete={expectedRevision:number;folderId:string;reviewedFolderIds:string[];reviewedProfileIds:string[];selectedDeleteProfileIds:string[];confirmed:boolean};
