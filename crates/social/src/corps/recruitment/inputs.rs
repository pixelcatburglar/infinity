//! Recruitment RPC input contracts from base_corporation and corp_ui_recruitment_const.
//! Masks are protocol bit positions, not copied resource labels. All remain 64-bit.
use super::*;
/// Client corp_ui_recruitment_const combined PVE/PVP/trade and area groups.
const PLAY:[i64;3]=[(1<<28)|(1<<25)|(1<<2)|(1<<43)|(1<<35)|(1<<36)|(1<<44)|(1<<40)|(1<<41),(1<<26)|(1<<31)|(1<<16)|(1<<17)|(1<<18)|(1<<19)|(1<<20)|(1<<21),(1<<24)|(1<<29)|(1<<13)|(1<<22)];
const AREAS:i64=(1<<12)|(1<<37)|(1<<38)|(1<<39);
/// Client OTHER_TYPEIDS and LANGUAGE_GROUPID's available languages.
const OTHER:i64=(1<<34)|(1<<0)|(1<<23);
const LANGUAGES:i64=(1<<1)|(1<<7)|(1<<8)|(1<<9)|(1<<10)|(1<<11)|(1<<42);
/// Client timezone mask has one bit per UTC hour.
const HOURS:i64=(1<<24)-1;
/// Client MAX_SELECTED_TYPES, MAX_SELECTED_AREAS, MAX_HOURS and appConst text/contact limits.
const MAX_PLAY:u32=4; const MAX_AREAS:u32=2; const MAX_HOURS:u32=8;
const MAX_RECRUITERS:usize=6; const MAX_TITLE:usize=40; const MAX_BODY:usize=1000;
fn integer(v:&Value)->Result<i64,CallError>{match v {Value::Int(n) if *n>=0=>Ok(*n),_=>Err(invalid())}}
fn language(v:&Value)->Result<Option<i64>,CallError>{if matches!(v,Value::None){Ok(None)}else{integer(v).map(Some)}}
fn mask(n:i64,allowed:i64)->Result<i64,CallError>{if n & !allowed==0 {Ok(n)}else{Err(invalid())}}
fn boolean(v:&Value)->Result<bool,CallError>{match v {Value::Bool(b)=>Ok(*b),Value::Int(0)=>Ok(false),Value::Int(1)=>Ok(true),_=>Err(invalid())}}
fn text(v:&Value,max:usize,required:bool)->Result<String,CallError>{let s=if !required && matches!(v,Value::None){return Ok(String::new());}else{v.as_text().ok_or_else(invalid)?};if (required&&s.trim().is_empty())||s.chars().count()>max {Err(invalid())} else {Ok(s.into_owned())}}
pub(in crate::corps) fn edit(call:&Call<'_>)->Result<Edit,CallError>{
    let creating=call.method=="CreateRecruitmentAd";
    if call.args.len()!=if creating{9}else{8} {return Err(invalid());}
    let a=call.args;
    let types=mask(integer(&a[1])?,PLAY.iter().fold(AREAS,|a,b|a|b))?;
    let play=types & !AREAS;
    if play.count_ones()>MAX_PLAY || (types & AREAS).count_ones()>MAX_AREAS || PLAY.iter().filter(|m|play & **m!=0).count()>1 {return Err(invalid());}
    let languages=language(&a[2])?;
    if let Some(n)=languages {mask(n,LANGUAGES)?;}
    let hours=mask(integer(&a[if creating{6}else{7}])?,HOURS)?;
    if hours.count_ones()>MAX_HOURS {return Err(invalid());}
    let kw=|name:&str|call.kwargs.get(name).ok_or_else(invalid);
    let sp=integer(if creating{&a[7]}else{kw("minSP")?})?;
    let other=mask(integer(if creating{&a[8]}else{kw("otherMask")?})?,OTHER)?;
    let ids=a[4].items().ok_or_else(invalid)?;
    if ids.len()>MAX_RECRUITERS {return Err(invalid());}
    let mut recruiters=Vec::with_capacity(ids.len());
    for v in ids {let id=integer(v)?;if id==0||recruiters.contains(&id){return Err(notify_error(text::RECRUITERS));} recruiters.push(id);}
    let days=integer(&a[if creating{0}else{6}])?;
    if days>MAX_DAYS||(creating&&days==0){return Err(invalid());}
    Ok(Edit{id:if creating{None}else{Some(integer(&a[0])?)},days,title:text(&a[5],MAX_TITLE,true)?,description:text(&a[3],MAX_BODY,false)?,types,languages,other,hours,sp,recruiters})
}
pub(in crate::corps) fn search(call:&Call<'_>)->Result<dao::Search,CallError>{
    if call.args.len()!=11{return Err(invalid());}
    let a=call.args;
    let rate=|v:&Value|->Result<f64,CallError>{v.as_float().filter(|r|r.is_finite()&&(0.0..=1.0).contains(r)).ok_or_else(invalid)};
    let types=mask(integer(&a[0])?,PLAY.iter().fold(AREAS,|a,b|a|b))?;
    let languages=language(&a[1])?;if let Some(n)=languages{mask(n,LANGUAGES)?;}
    let min_members=integer(&a[5])?;let max_members=integer(&a[6])?;
    if min_members>max_members{return Err(invalid());}
    Ok(dao::Search{types,languages,exclude_alliances:boolean(&a[2])?,exclude_friendly:boolean(&a[3])?,sp:if matches!(a[4],Value::None){i64::MAX}else{integer(&a[4])?},min_members,max_members,isk_tax:rate(&a[7])?,lp_tax:rate(&a[8])?,hours:mask(integer(&a[9])?,HOURS)?,other:mask(integer(&a[10])?,OTHER)?})
}
