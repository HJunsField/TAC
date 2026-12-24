// Small, staged module warmup only; never mounts a dialog or invokes native log APIs.
export function memoizedDialogLoader<T>(load:()=>Promise<T>):()=>Promise<T>{
 let cached:Promise<T>|undefined;
 return ()=>cached??=(Promise.resolve().then(load).catch(error=>{cached=undefined;throw error}));
}
export type DialogWarmupScheduler={visible:()=>boolean;after:(ms:number,cb:()=>void)=>void;idle:(cb:()=>void)=>void};
export function scheduleUtilityDialogWarmup(loaders:ReadonlyArray<()=>Promise<unknown>>,scheduler:DialogWarmupScheduler):void{
 let index=0;
 const next=()=>{
  if(index>=loaders.length||!scheduler.visible())return;
  scheduler.idle(()=>{
   if(!scheduler.visible()||index>=loaders.length)return;
   const load=loaders[index++];
   void Promise.resolve().then(load).catch(()=>undefined).then(()=>{
    if(index<loaders.length&&scheduler.visible())scheduler.after(300,next);
   });
  });
 };
 if(loaders.length)scheduler.after(650,next);
}
