//! Integer conservation checks; real player flows run in the shared Hub harness.
use infinity_storage::dao::skyhooks::StockRow;
use infinity_sde::sov_resources::Reagent;
use super::production::{advance,cutover};
#[test]
fn odd_cycles_preserve_split_phase_across_secure_withdrawal_and_read_boundaries() {
    let definition=Reagent {type_id:1,cycle_period:1,amount_per_cycle:1,secured_capacity:100,secured_percentage:50,unsecured_capacity:100};
    let seed=StockRow {item_id:1,type_id:1,secure:0,surplus:0,phase:0,split_phase:0,credit_num:0,credit_den:1,secure_credit_num:0,secure_credit_den:1};
    let mut frequent=seed.clone();let mut batched=seed;
    let second=infinity_core::time::filetime_ticks_from_seconds(1);
    for _ in 0..3 {advance(&mut frequent,&definition,second).unwrap();}
    advance(&mut batched,&definition,second*3).unwrap();
    assert_eq!(frequent,batched);
    assert_eq!((frequent.secure,frequent.surplus,frequent.split_phase),(1,2,50));
    frequent.secure-=1;
    advance(&mut frequent,&definition,second).unwrap();
    assert_eq!((frequent.secure,frequent.surplus,frequent.split_phase),(1,2,0));
    assert_eq!(frequent.secure+frequent.surplus+1,4);
}
#[test]
fn partial_cycle_and_full_compartment_overflow_do_not_create_or_discard_available_room() {
    let definition=Reagent {type_id:1,cycle_period:2,amount_per_cycle:3,secured_capacity:4,secured_percentage:50,unsecured_capacity:4};
    let mut stock=StockRow {item_id:1,type_id:1,secure:4,surplus:0,phase:0,split_phase:0,credit_num:0,credit_den:1,secure_credit_num:0,secure_credit_den:1};
    let second=infinity_core::time::filetime_ticks_from_seconds(1);
    advance(&mut stock,&definition,second).unwrap();
    assert_eq!((stock.secure,stock.surplus,stock.phase),(4,0,second));
    advance(&mut stock,&definition,second).unwrap();
    assert_eq!((stock.secure,stock.surplus,stock.phase,stock.split_phase),(4,3,0,50));
    stock.secure-=4;
    advance(&mut stock,&definition,second*2).unwrap();
    assert_eq!((stock.secure,stock.surplus,stock.phase,stock.split_phase),(2,4,0,0));
}
#[test]
fn definition_cutover_freezes_old_fraction_and_new_elapsed_only_uses_current_rate() {
    let old=Reagent {type_id:1,cycle_period:10,amount_per_cycle:3,secured_capacity:100,secured_percentage:50,unsecured_capacity:100};
    let new=Reagent {cycle_period:4,amount_per_cycle:8,..old.clone()};
    let second=infinity_core::time::filetime_ticks_from_seconds(1);
    let mut stock=StockRow {item_id:1,type_id:1,secure:0,surplus:0,phase:0,split_phase:0,credit_num:0,credit_den:1,secure_credit_num:0,secure_credit_den:1};
    advance(&mut stock,&old,second*5).unwrap();
    cutover(&mut stock,&old).unwrap();
    assert_eq!((stock.secure,stock.surplus,stock.phase,stock.credit_num,stock.credit_den),(0,1,0,1,2));
    let boundary=stock.clone();
    cutover(&mut stock,&new).unwrap();
    assert_eq!(stock,boundary,"a zero-time second publication must not pay the old fraction twice");
    let mut restored=stock.clone();
    advance(&mut stock,&new,second*4).unwrap();
    advance(&mut restored,&new,second*2).unwrap();
    assert_eq!(restored.secure+restored.surplus,1,"old fractional time cannot complete an old-rate cycle after publication");
    advance(&mut restored,&new,second*2).unwrap();
    assert_eq!(stock,restored);
    assert_eq!((stock.secure+stock.surplus,stock.credit_num,stock.credit_den),(9,1,2));
    let mut full=StockRow {secure:100,surplus:100,phase:second*5,..boundary};
    cutover(&mut full,&old).unwrap();
    assert_eq!((full.credit_num,full.credit_den),(0,1),"full compartments discard earned overflow including its fractional tail");
    full.secure=0;full.surplus=0;
    cutover(&mut full,&new).unwrap();
    assert_eq!(full.secure+full.surplus,0,"discarded capacity overflow cannot return when space is freed");
    let secured=Reagent {amount_per_cycle:1,secured_percentage:100,..old.clone()};
    let unsecured=Reagent {secured_percentage:0,..secured.clone()};
    let mut ratio=StockRow {item_id:1,type_id:1,secure:0,surplus:0,phase:0,split_phase:0,credit_num:0,credit_den:1,secure_credit_num:0,secure_credit_den:1};
    advance(&mut ratio,&secured,second*5).unwrap();
    cutover(&mut ratio,&secured).unwrap();
    assert_eq!((ratio.credit_num,ratio.credit_den,ratio.split_phase),(1,2,50));
    advance(&mut ratio,&unsecured,second*5).unwrap();
    cutover(&mut ratio,&unsecured).unwrap();
    assert_eq!((ratio.secure,ratio.surplus,ratio.split_phase),(0,1,50),"the old secured half remains owed after an unsecured-policy boundary");
    let mut restart=ratio.clone();
    for projected in [&mut ratio,&mut restart] {
        advance(projected,&secured,second*5).unwrap();
        cutover(projected,&secured).unwrap();
        advance(projected,&unsecured,second*5).unwrap();
        cutover(projected,&unsecured).unwrap();
    }
    assert_eq!(ratio,restart);
    assert_eq!((ratio.secure,ratio.surplus,ratio.credit_num,ratio.split_phase,ratio.secure_credit_num),(1,1,0,0,0),"two old secured halves and two new unsecured halves retain their original split");
    let thirds_secured=Reagent {cycle_period:3,..secured};
    let thirds_unsecured=Reagent {secured_percentage:0,..thirds_secured.clone()};
    let mut thirds=StockRow {secure:0,surplus:0,..ratio};
    advance(&mut thirds,&thirds_secured,second).unwrap();
    cutover(&mut thirds,&thirds_secured).unwrap();
    assert_eq!((thirds.split_phase,thirds.secure_credit_num,thirds.secure_credit_den),(33,1,300),"a secured third must not round to 33 hundredths");
    advance(&mut thirds,&thirds_unsecured,second*2).unwrap();
    cutover(&mut thirds,&thirds_unsecured).unwrap();
    advance(&mut thirds,&thirds_secured,second*2).unwrap();
    cutover(&mut thirds,&thirds_secured).unwrap();
    advance(&mut thirds,&thirds_unsecured,second).unwrap();
    cutover(&mut thirds,&thirds_unsecured).unwrap();
    assert_eq!((thirds.secure,thirds.surplus,thirds.credit_num,thirds.split_phase,thirds.secure_credit_num),(1,1,0,0,0));
}
