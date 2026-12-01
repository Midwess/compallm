use sec::entity::Entities;
use std::rc::Rc;

#[test]
fn reusing_a_slot_rejects_stale_entity_ids() {
    let mut entities = Entities::default();
    let first = entities.spawn(Rc::new(String::from("first")));
    let second = entities.spawn(Rc::new(String::from("second")));
    *entities.get_mut(first).unwrap() = Rc::new(String::from("updated"));
    assert_eq!(entities.despawn(first).as_deref().unwrap(), "updated");
    assert!(entities.despawn(first).is_none());

    let replacement = entities.spawn(Rc::new(String::from("replacement")));
    assert_eq!(replacement.index(), first.index());
    assert_eq!(
        replacement.generation(),
        first.generation().after_versions(1)
    );
    assert!(entities.get(first).is_none());
    assert!(entities.get_mut(first).is_none());
    assert!(entities.despawn(first).is_none());
    assert_eq!(entities.get(second).unwrap().as_str(), "second");
    assert_eq!(entities.get(replacement).unwrap().as_str(), "replacement");
    assert!(entities.get_disjoint_mut([first, second]).is_none());
    assert!(entities.get_disjoint_mut([second, second]).is_none());
}
