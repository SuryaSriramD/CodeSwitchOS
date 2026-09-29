const {test}=require('node:test'),assert=require('node:assert/strict'),fs=require('node:fs'),os=require('node:os'),path=require('node:path');
test('Installed Rust LSP follows modules and renames against unsaved buffers without running project hooks',async()=>{
 const root=fs.mkdtempSync(path.join(os.tmpdir(),'codeswitch-rust-'));let service;
 try{
  fs.mkdirSync(path.join(root,'src'));fs.mkdirSync(path.join(root,'.cargo'));
  fs.writeFileSync(path.join(root,'Cargo.toml'),'[package]\nname="codeswitch_rust_fixture"\nversion="0.1.0"\nedition="2021"\nbuild="build.rs"\n');
  fs.writeFileSync(path.join(root,'build.rs'),'fn main(){ std::fs::write("build-ran", "bad").unwrap(); }');
  fs.writeFileSync(path.join(root,'.cargo/config.toml'),'[build]\nrustc="/never/execute/project/rustc"\n');
  fs.writeFileSync(path.join(root,'rust-toolchain.toml'),'[toolchain]\nchannel="nonexistent-project-override"\n');
  const input='mod math;\npub fn answer() -> i32 { math::sum(2, 3) }\n';
  fs.writeFileSync(path.join(root,'src/lib.rs'),input);fs.writeFileSync(path.join(root,'src/math.rs'),'pub fn sum(a: i32, b: i32) -> i32 { a + b }\n');
  service=await require('./rust.cjs').createRust(root);
  const overlay=input.replace('sum(2, 3)','sum(20, 3)');await service({method:'sync',documents:[{path:'src/lib.rs',content:overlay}]});
  let definitions=[];for(let i=0;i<30;i++){definitions=await service({method:'definition',path:'src/lib.rs',offset:overlay.indexOf('sum')+1});if(definitions.length)break;await new Promise(resolve=>setTimeout(resolve,100));}
  assert.equal(definitions[0]?.path,'src/math.rs');
  const edits=await service({method:'rename',path:'src/lib.rs',offset:overlay.indexOf('sum')+1,name:'add'});
  assert.equal(edits.length,2);assert(edits.find(edit=>edit.path==='src/lib.rs').content.includes('20'));
  assert.equal(fs.readFileSync(path.join(root,'src/lib.rs'),'utf8'),input);assert(!fs.existsSync(path.join(root,'build-ran')));assert(!fs.existsSync(path.join(root,'Cargo.lock')));assert(!fs.existsSync(path.join(root,'target')));
  await assert.rejects(service({method:'definition',path:'../outside.rs',offset:0}),/relative/);
 }finally{await service?.close();fs.rmSync(root,{recursive:true,force:true});}
});
