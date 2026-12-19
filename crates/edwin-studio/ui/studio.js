"use strict";
const {invoke} = window.__TAURI__.core;
const $ = (q) => document.querySelector(q);
const all = (q) => [...document.querySelectorAll(q)];
const esc = (v) => String(v ?? "").replace(/[&<>"']/g, (x) => ({"&":"&amp;","<":"&lt;",">":"&gt;",'"':"&quot;","'":"&#39;"})[x]);
const icons = {
  play:"M6 4v16l13-8z",
  plus:"M12 5v14M5 12h14", refresh:"M20 11a8 8 0 1 0-2 6M20 4v7h-7",
  drive:"M4 4h16l2 10v5H2v-5zM2 14h20M6 16.5h1",
  swap:"m8 9 4-4 4 4m-8 6 4 4 4-4",
  folder:"M2 6a2 2 0 0 1 2-2h6l2 3h8a2 2 0 0 1 2 2v9a2 2 0 0 1-2 2H4a2 2 0 0 1-2-2zM3 10h18",
  grid:"M3 3h7v7H3zM14 3h7v7h-7zM3 14h7v7H3zM14 14h7v7h-7z",
  save:"M4 3h13l4 4v14H3V3zM7 3v6h9V3M7 21v-8h10v8",
  search:"M18 10.5a7.5 7.5 0 1 1-15 0 7.5 7.5 0 0 1 15 0zM16 16l5 5",
  layers:"M2 7 12 2l10 5-10 5zM2 12l10 5 10-5M2 17l10 5 10-5",
  box:"M3 7l9-5 9 5v10l-9 5-9-5zM3 7l9 5 9-5M12 12v10M7 5l10 5",
  lock:"M5 10h14v11H5zM8 10V7a4 4 0 1 1 8 0v3M12 15v2",
  shield:"M12 2 3 6v5q0 7 9 11 9-4 9-11V6zM8 12l3 3 5-6",
  tune:"M3 7h5m5 0h8M3 17h9m5 0h4M8 7a2.5 2.5 0 1 0 5 0 2.5 2.5 0 1 0-5 0M12 17a2.5 2.5 0 1 0 5 0 2.5 2.5 0 1 0-5 0",
  file:"M5 2h9l5 5v15H5zM14 2v6h5M9 12h6M9 16h5",
  guide:"M12 6Q7 3 2 5v14q5-2 10 1 5-3 10-1V5q-5-2-10 1v14",
  agent:"M12 2q1 9 10 10-9 1-10 10Q11 13 2 12 11 11 12 2z",
  team:"M15 21v-3a5 5 0 0 0-5-5H7a5 5 0 0 0-5 5v3M12 7a3.5 3.5 0 1 1-7 0 3.5 3.5 0 1 1 7 0M16 4a3.5 3.5 0 0 1 0 7M18 14q4 1 4 7",
  org:"M2 21h20M5 21V3h11v18M16 10h4v11M9 7h3M9 11h3M9 15h3"
};
const icon=(key,size=17)=>`<svg class="icon" aria-hidden="true" width="${size}" height="${size}" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.75" stroke-linecap="round" stroke-linejoin="round"><path d="${icons[key]}"/></svg>`;
all("[data-icon]").forEach(el=>el.insertAdjacentHTML("afterbegin",icon(el.dataset.icon)));

const state={items:[],id:null,doc:null,config:null,preview:null,revision:0,busy:false};
const dirty=()=>!!state.doc && JSON.stringify(state.doc.config)!==JSON.stringify(state.config);
const title=(item)=>String(item.name||item.id).replace(/^Edwin\s+/i,"");
let timer;
function notify(message, fail=false){
  const el=$("#notice");
  el.textContent=message;
  el.className=fail?"fail":"";
  el.hidden=false;
  clearTimeout(timer);
  timer=setTimeout(()=>el.hidden=true,fail?7000:3200);
}
function action(selector,fn){
  $(selector).onclick=async event=>{
    try{await fn(event);}catch(error){notify(error,true);}
  };
}
function modal(title,body,buttons){
  const m=$("#modal");
  $("#form h2").textContent=title;
  $("#form .content").innerHTML=body;
  $("#form .actions").innerHTML=buttons;
  if(!m.open)m.showModal();
}
function ask(heading,body,ok){
  return new Promise(resolve=>{
    modal(heading,body,`<button type="button" id="cancel">취소</button><button class="primary">${ok}</button>`);
    let fields=null;
    $("#modal").onclose=()=>{
      $("#modal").onclose=null;
      $("#form").onsubmit=null;
      resolve(fields);
    };
    $("#cancel").onclick=()=>$("#modal").close();
    $("#form").onsubmit=(event)=>{
      event.preventDefault();
      fields=Object.fromEntries(new FormData(event.target));
      $("#modal").close();
    };
  });
}
const leave=async()=>!dirty() || await ask("저장하지 않은 변경 사항","<p>현재 편집한 내용을 버리고 계속할까요?</p>","변경 버리기");
function tab(name){
  all("[data-tab]").forEach(el=>el.classList.toggle("on",el.dataset.tab===name));
  all(".panel").forEach(el=>el.hidden=el.id!==name);
}
all("[data-tab]").forEach(el=>el.onclick=()=>tab(el.dataset.tab));
function tree(){
  const seen=new Set();
  const draw=(item,depth)=>{
    if(seen.has(item.id))return "";
    seen.add(item.id);
    const children=state.items.filter(child=>child.parents?.[0]===item.id);
    return `<button class="plain ${depth?"child":""} ${state.id===item.id?"chosen":""}" style="padding-left:${10+Math.min(depth,4)*19}px" title="${esc(item.id)}" data-id="${esc(item.id)}">${icon(depth?"team":"org")}<span>${esc(title(item))}</span></button>`+children.map(c=>draw(c,depth+1)).join("");
  };
  $("#tree").innerHTML=[...state.items.filter(i=>!i.parents?.length),...state.items].map(i=>draw(i,0)).join("");
}
function empty(message){
  $("main").hidden=true;
  $("#empty").hidden=false;
  $("#empty p").textContent=message;
}
async function load(choose=false,preferred=null){
  const result=await invoke("organizations",{choose});
  if(!result)return;
  state.items=result.items;
  $("#rootpath").textContent=result.path.split(/[\\/]/).pop()||result.path;
  $("#root").title=result.path+" · 작업 폴더 변경";
  const current=state.items.find(i=>i.id===preferred)||state.items.find(i=>i.parents?.length&&!i.error)||state.items[0];
  await select(current?.id);
}
async function select(id){
  const rev=++state.revision;
  state.id=id;
  state.doc=null;
  state.preview=null;
  tree();
  if(!id)return empty("새 배포판을 만들거나 edition.yaml이 있는 조직들의 상위 폴더를 선택하세요.");
  try {
    const doc=await invoke("read_edition",{id});
    if(rev!==state.revision)return;
    state.doc=doc;
    state.config=structuredClone(doc.config);
    $("main").hidden=false;
    $("#empty").hidden=true;
    $("#query").value="";
    $("#offline").checked=false;
    tab("skills");
    settings();
    await update();
  }catch(err){if(rev===state.revision)empty(String(err));}
}
function cards(){
  const q=$("#query").value.trim().toLowerCase();
  const config=state.config;
  const selected=config.skills||[];
  const inherited=(state.preview?.skills||[]).filter(s=>s.owner!==state.id);
  const local=[...state.doc.local];
  for(const name of selected){
    if(!local.some(s=>s.name===name))local.push({name,error:"스킬 폴더가 없습니다. 선택을 해제하거나 파일을 확인하세요."});
  }
  const group=(heading,items,locked)=>{
    const list=items.filter(s=>[s.title,s.name,s.description].some(t=>String(t||"").toLowerCase().includes(q)));
    if(!list.length)return "";
    return `<h3>${heading}<span>${list.length}</span></h3>`+list.map(s=>{
      const checked=selected.includes(s.name);
      const owner=state.items.find(i=>i.id===s.owner);
      const details=s.error||[locked&&owner?title(owner):null,s.guide?"가이드":"에이전트",s.name].filter(Boolean).join("  ·  ");
      return `<label class="card ${locked?"":"choice"} ${checked&&!locked?"picked":""}" title="${esc(s.description)}">
        <span class="kind">${icon(s.guide?"guide":"agent",21)}</span>
        <span class="text"><strong>${esc(s.title||s.name)}</strong><p class="${s.error?"error":""}">${esc(details)}</p></span>
        ${locked?icon("lock"):`<input type="checkbox" value="${esc(s.name)}" ${checked?"checked":""}>`}</label>`;
    }).join("");
  };
  $("#count").textContent=inherited.length+local.length;
  $("#cards").innerHTML=group("상위 조직에서 상속",inherited,true)+group("이 조직의 스킬",local,false)||
    `<p class="hint">${q?"검색 결과가 없습니다.":"스킬 가져오기로 SKILL.md가 있는 폴더를 추가하세요."}</p>`;
}
$("#query").oninput=cards;
function summary(){
  $("#save").disabled=!dirty()||!state.preview;
  $("#dirty").hidden=!dirty();
  $("#preview").disabled=$("#build").disabled=!state.preview;
  $("#verify").disabled=!state.preview?.exists;
  employeeButton();
  const c=state.config,p=state.preview;
  $("h1").textContent=c.name||state.id;
  $("#crumb").textContent=[...(c.extends||[]),state.id].join("  /  ");
  $("#filename").textContent=p?p.installer.split(/[\\/]/).pop():"설치 파일";
  $("#ver").textContent=c.version||"—";
  $("#amount").textContent=p?p.skills.length+"개":"—";
  $("#model").textContent=p?p.edition.llm?.model||(p.edition.policy.allowCustomEndpoint&&p.edition.policy.allowExternalLlm?"사용자 설정":"사용 안 함"):"—";
}
async function update(){
  const rev=++state.revision;
  state.preview=null;
  summary();
  const status=$("#status");
  status.className="";
  status.textContent="검증 중";
  $("#problem").hidden=true;
  try{
    const p=await invoke("preview",{id:state.id,config:state.config});
    if(rev!==state.revision)return;
    state.preview=p;
    for(const el of all(".setting select")){
      const [section,key]=el.dataset.field.split(".");
      if(!el.value){
        el.options[0].textContent="상속 · "+(p.edition[section][key]?"허용":"차단");
      }
    }
    status.className="ok";
    status.textContent="검증 완료";
    const warnings=p.skills.flatMap(s=>s.warnings);
    if(warnings.length){$("#problem").hidden=false;$("#problem").textContent=warnings.join(" ");}
  }catch(err){
    if(rev!==state.revision)return;
    status.className="bad";
    status.textContent="확인 필요";
    $("#problem").hidden=false;
    $("#problem").textContent=String(err);
  }
  cards();
  summary();
}
function toggle(name,checked){
  const config=state.config;
  const list=new Set(config.skills||[]);
  if(checked)list.add(name);else list.delete(name);
  config.skills=[...list];
  if(config.overrides)config.overrides=config.overrides.filter(n=>list.has(n));
  if(checked && state.preview?.skills.some(s=>s.name===name&&s.owner!==state.id)){
    config.overrides=[...new Set([...(config.overrides||[]),name])];
    notify("같은 이름의 상위 스킬을 이 조직의 스킬로 대체합니다.");
  }
  return update();
}
$("#cards").onchange=(e)=>toggle(e.target.value,e.target.checked);

const features={
  guide:["단계별 가이드","Windows 화면과 웹 가이드"],browser:["브라우저","웹 스킬과 웹 가이드 실행"],webTask:["자유 웹 작업","스킬을 지정하지 않은 웹 요청"],recorder:["가이드 녹화기","개인 스킬로 웹 가이드 저장"],repos:["저장소 검색","로컬 저장소 찾기와 열기"],setup:["개발환경 셋업","도구 설치와 빌드"],github:["GitHub","계정 연결과 Actions 실패 조회"]
};
const policies={
  allowPersonalSkills:["개인 스킬","공식 스킬과 이름이 다른 개인 스킬 추가"],allowScreenshots:["스크린샷 전송","모델이 브라우저 화면을 이미지로 읽기"],allowExternalLlm:["외부 모델 사용","사용자 지정 주소도 허용해야 변경 가능"],allowCustomEndpoint:["사용자 지정 주소","사용자가 LLM 서버 주소 변경"]
};
function field(key,label,value,placeholder="",wide=false){
  return `<label class="field ${wide?"wide":""}">${label}<input data-field="${key}" value="${esc(value)}" placeholder="${esc(placeholder)}"></label>`;
}
function flags(section,options){
  return Object.entries(options).map(([key,[title,description]])=>{
    const value=state.config[section]?.[key];
    return `<label class="setting"><span>${title}<small>${description}</small></span><select data-field="${section}.${key}">
      <option value="">상속 / 기본값</option><option value="true" ${value===true?"selected":""}>허용</option><option value="false" ${value===false?"selected":""}>차단</option>
    </select></label>`;
  }).join("");
}
function settings(){
  const c=state.config;
  $("#config").innerHTML=`<h2>기본 정보</h2><div class="fields">
    ${field("name","표시 이름",c.name)}${field("version","배포판 버전",c.version,"1.0.0")}
    ${field("extends","상위 배포판 ID",(c.extends||[]).join(", "),"여러 개는 쉼표로 구분",true)}
    ${field("branding.organization","조직명",c.branding?.organization,"상위 설정 사용")}${field("branding.support","문의처",c.branding?.support,"상위 설정 사용")}</div>
    <h2>기능</h2><p class="hint">상위에서 차단한 기능은 켤 수 없습니다. 상위 설정이 없으면 기본값은 차단입니다.</p>${flags("features",features)}`;
  $("#policy").innerHTML=`<h2>LLM 게이트웨이</h2><div class="fields">
    ${field("llm.baseUrl","HTTPS 주소",c.llm?.baseUrl,"https://llm.example.com/v1",true)}
    ${field("llm.model","모델 이름",c.llm?.model,"주소와 모델을 모두 비우면 상위 설정 사용",true)}</div>
    <h2>웹 접근</h2><div class="fields">
    <label class="field wide">허용 사이트<select id="siteMode"><option value="inherit">상위 설정 사용</option><option value="list">목록에 있는 호스트만 허용</option></select></label>
    <label class="field wide" id="hosts">호스트 이름<textarea rows="3" data-field="policy.allowedSites" placeholder="한 줄에 하나씩 입력하세요. 빈 목록은 모든 사이트를 차단합니다.">${esc(c.policy?.allowedSites?.join("\n"))}</textarea></label></div>
    <h2>사용 권한</h2>${flags("policy",policies)}`;
  $("#siteMode").value=c.policy?.allowedSites?"list":"inherit";
  $("#hosts").hidden=$("#siteMode").value==="inherit";
}
function change(event){
  const el=event.target;
  let key=el.dataset.field;
  const c=state.config;
  let value=el.value.trim();
  if(el.id==="siteMode"){
    $("#hosts").hidden=value==="inherit";
    key="policy.allowedSites";
    value=$("#hosts textarea").value;
  }
  if(!key)return;
  if(key==="extends")value=value.split(",").map(x=>x.trim()).filter(Boolean);
  if(key==="policy.allowedSites")value=$("#hosts").hidden?undefined:value.split("\n").map(x=>x.trim()).filter(Boolean);
  else if(el.tagName==="SELECT")value=value===""?undefined:value==="true";
  const [section,prop]=key.split(".");
  if(!prop)c[section]=value;
  else {
    c[section]??={};
    if(value===undefined)delete c[section][prop];else c[section][prop]=value;
    if(section==="llm"&&!c.llm.baseUrl&&!c.llm.model)delete c.llm;
    else if(!Object.keys(c[section]).length)delete c[section];
  }
  update();
}
$("#config").oninput=$("#policy").oninput=change;
action("#tree",async e=>{
  const id=e.target.closest("[data-id]")?.dataset.id;
  if(id&&id!==state.id&&await leave())await select(id);
});
action("#refresh",async()=>{if(await leave())await load(false,state.id);});
action("#root",async()=>{if(await leave())await load(true);});
action("#choose",()=>$("#root").click());
const output=()=>invoke("open_folder",{id:null});
action("#output",output);
action("#location",()=>invoke("open_folder",{id:state.id}));
function employeeButton(){
  const btn=$("#employee-start");
  btn.disabled=!state.preview||state.launching||!!state.employee;
  btn.title=state.employee?"왼쪽에서 체험을 종료한 뒤 현재 구성으로 다시 실행하세요."
    :"저장하지 않은 편집 내용도 포함해 별도 환경에서 실행합니다.";
}
async function employeeStatus(){
  const session=await invoke("employee_status");
  state.employee=session;
  $("#employee-session").hidden=!session;
  if(session){
    const [name,running]=session;
    $("#employee-state").textContent=running?"직원 화면 체험 중":"체험 종료 중…";
    $("#employee-name").textContent=$("#employee-name").title=name;
    $("#employee-show").disabled=$("#employee-stop").disabled=!running;
  }
  employeeButton();
}
action("#employee-start",async()=>{
  if(!state.preview||state.launching||state.employee)return;
  state.launching=true;
  employeeButton();
  try{
    await invoke("start_employee",{id:state.id,config:state.config});
  }finally{
    state.launching=false;
    await employeeStatus();
  }
});
action("#employee-show",()=>invoke("show_employee"));
action("#employee-stop",async()=>{
  await invoke("stop_employee");
  await employeeStatus();
});
window.__TAURI__.event.listen("employee-ended",async e=>{
  await employeeStatus();
  if(e.payload)notify(e.payload,true);
}).then(employeeStatus).catch(e=>notify(e,true));
action("#new",async()=>{
  if(!await leave())return;
  const fields=await ask("새 배포판",`<div class="fields">
    <label class="field">배포판 ID<input required name="id" placeholder="team-a" maxlength="64" pattern="[a-z0-9](?:[a-z0-9]|-)*"></label>
    <label class="field">표시 이름<input required name="name" placeholder="Edwin A팀"></label>
    <label class="field wide">상위 조직<select name="parent"><option value="">없음</option>
    ${state.items.map(i=>`<option value="${esc(i.id)}" ${i.id===state.id?"selected":""}>${esc(title(i))} (${esc(i.id)})</option>`).join("")}</select></label></div>
    <p>ID는 폴더 이름으로 쓰입니다. 영문 소문자, 숫자, 하이픈을 사용하세요.</p>`,"새로 만들기");
  if(!fields)return;
  await invoke("create_edition",{...fields,parent:fields.parent||null});
  await load(false,fields.id);
});
action("#import",async()=>{
  const id=state.id;
  const name=await invoke("import_skill",{id});
  if(!name||id!==state.id)return;
  state.doc.local=(await invoke("read_edition",{id})).local;
  $("#query").value="";
  await toggle(name,true);
  notify("스킬을 조직 폴더에 복사했습니다. 선택을 유지하려면 설정을 저장하세요.");
});
action("#save",async()=>{
  const ok=await ask("설정 저장","<p>설정을 검증하고 edition.yaml을 다시 작성합니다. 주석과 서식이 바뀔 수 있습니다. 직전 원본은 edition.yaml.bak에 보관됩니다.</p>","저장");
  if(!ok)return;
  await invoke("save_edition",{id:state.id,original:state.doc.original,config:state.config});
  await load(false,state.id);
  notify("배포판 설정을 저장했습니다.");
});
action("#preview",async()=>{
  await update();
  if(!state.preview)return;
  modal("최종 구성 미리보기",`<p>${esc(state.preview.installer)}</p><pre>${esc(JSON.stringify({edition:state.preview.edition,skills:state.preview.skills},null,2))}</pre>`,'<button type="button" id="close">닫기</button>');
  $("#close").onclick=()=>$("#modal").close();
});
$("#modal").oncancel=e=>{if(state.busy)e.preventDefault();};
window.__TAURI__.event.listen("build-line",e=>{
  const log=$("#log");
  if(!log)return;
  log.textContent=(log.textContent+"\n"+e.payload).slice(-24000);
  log.scrollTop=log.scrollHeight;
});
async function produce(check){
  await update();
  const p=state.preview;
  if(!p)return;
  if(!check){
    const yes=await ask("설치 파일 만들기",`<p><b>${esc(p.installer)}</b></p><p>스킬 ${p.skills.length}개 · ${$("#offline").checked?"WebView2 포함":"기본 설치"}</p>
      ${dirty()?"<p>현재 편집 내용으로 빌드합니다. 원본 설정 파일은 바뀌지 않습니다.</p>":""}
      ${p.exists?"<p class='error'>같은 이름의 기존 설치 파일은 구성이 같을 때만 교체합니다.</p>":""}`,"빌드 시작");
    if(!yes)return;
  }
  state.busy=true;
  modal(check?"설치 파일 검증 중":"Windows 설치 파일 생성 중",`<p>${esc(p.installer)}</p><pre id="log">${check?"설치 파일을 읽고 있습니다…":"배포판을 검증하고 있습니다. 빌드에 몇 분 걸릴 수 있습니다."}</pre>`,"");
  try {
    await invoke("produce",{id:state.id,config:state.config,check,offline:$("#offline").checked,replace:p.exists});
    $("#form h2").textContent=check?"검증 완료":"설치 파일 생성 완료";
    $("#log").textContent+=check?"\n배포판 ID와 포함된 스킬 및 설정이 일치합니다.":"\n설치 파일을 dist 폴더에 저장했습니다.";
  }catch(error){
    $("#form h2").textContent=check?"검증 실패":"빌드 실패";
    $("#log").textContent+="\n"+error;
  }finally{
    state.busy=false;
    $("#log").scrollTop=$("#log").scrollHeight;
    $("#form .actions").innerHTML='<button type="button" id="close">닫기</button><button type="button" class="primary" id="show">결과 폴더 열기</button>';
    $("#close").onclick=()=>$("#modal").close();
    action("#show",output);
    await update();
  }
}
action("#verify",()=>produce(true));
action("#build",()=>produce(false));
window.__TAURI__.window.getCurrentWindow().onCloseRequested(async(event)=>{
  if(state.busy){event.preventDefault();return;}
  if(dirty()){
    event.preventDefault();
    if($("#modal").open){$("#modal").close();return;}
    if(await leave())await window.__TAURI__.window.getCurrentWindow().destroy();
  }
});
load().catch(e=>empty(String(e)));
