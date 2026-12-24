// Production startup never loads development probes without exact native capability.
// Renderer query parameters/localStorage/environment cannot grant either capability.
export type DevProbe='fixture'|'ordinary'|null;
export type NativePortRead=(command:'selftest_port'|'ordinary_probe_port')=>Promise<unknown>;
const valid=(v:unknown):boolean=>typeof v==='number'&&Number.isInteger(v)&&v>=1&&v<=65535;
async function read(reader:NativePortRead,command:'selftest_port'|'ordinary_probe_port'){try{return await reader(command)}catch{return null}}
export async function chooseDevelopmentProbe(reader:NativePortRead):Promise<DevProbe>{
 const [f,o]=await Promise.all([read(reader,'selftest_port'),read(reader,'ordinary_probe_port')]);
 const fixture=valid(f),ordinary=valid(o);
 if(fixture===ordinary)return null; // denied or inconsistent capability: no module
 return fixture?'fixture':'ordinary';
}
