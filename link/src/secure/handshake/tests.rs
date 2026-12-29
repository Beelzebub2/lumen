use super::*;
use crate::message::{Clip, Status};
use crate::Message;

const KEY: [u8; 32] = [7; 32];

fn saved(pc: &str, key: [u8; 32], fresh: bool) -> Saved {
    Saved { pc: pc.into(), key, fresh }
}

fn never(_: bool) -> Result<(), Hand> {
    panic!("no PIN was used")
}

fn judged(right: bool) -> Result<(), Hand> {
    right.then_some(()).ok_or_else(|| Hand::refusal(codes::BAD_PIN))
}

fn link(phone: &Saved, pc: &Saved) -> Result<(Session, Session), LinkError> {
    let (phone_side, challenge) = PhoneHandshake::start(Channel::Link, "phone-1", None);
    let (pc_side, answer) = PcHandshake::answer(Channel::Link, &challenge, "phone-1", pc)?;
    let proven = phone_side.finish(&answer, &[saved("pc-0", [9; 32], true), phone.clone()], never).map_err(|hand| refused(&hand))?;
    assert_eq!(proven.who, Who::Saved("pc-1".into()));
    Ok((pc_side.finish(&proven.reply)?, proven.session))
}

fn pair() -> (Session, Session) {
    link(&saved("pc-1", KEY, true), &saved("pc-1", KEY, true)).unwrap()
}

/// Takes away what a phone before 1.12 doesn't send, or what someone in between took out.
fn stripped(challenge: Hand) -> Hand {
    let Hand::Challenge { v, phone, nonce, .. } = challenge else { panic!("a challenge") };
    Hand::Challenge { v, phone, nonce, fresh: None }
}

#[test]
fn both_sides_read_each_other() {
    let (mut pc, mut phone) = pair();
    assert!(pc.is_fresh() && phone.is_fresh());
    let clip = Message::Clip(Clip::text("hello from the PC", false));
    assert_eq!(phone.open(&pc.seal(&clip)).unwrap(), clip);
    let status = Message::Status(Status { battery: Some(64), charging: false, dnd: true, ..Status::default() });
    assert_eq!(pc.open(&phone.seal(&status)).unwrap(), status);
    assert_eq!(pc.open(&phone.seal(&Message::Ping)).unwrap(), Message::Ping);
}

#[test]
fn tampered_replayed_and_reflected_frames_do_not_open() {
    let (mut pc, mut phone) = pair();
    let mut frame = pc.seal(&Message::Ring { on: true });
    frame[3] ^= 1;
    assert_eq!(phone.open(&frame), Err(LinkError::Sealed));

    let (mut pc, mut phone) = pair();
    let frame = pc.seal(&Message::Ring { on: true });
    assert!(phone.open(&frame).is_ok());
    assert_eq!(phone.open(&frame), Err(LinkError::Sealed), "the same frame twice");

    let (mut pc, _) = pair();
    let frame = pc.seal(&Message::Ping);
    assert_eq!(pc.open(&frame), Err(LinkError::Sealed), "a frame sent back to its sender");
}

#[test]
fn a_frame_of_one_connection_opens_in_no_other() {
    let ((mut pc, _), (_, mut phone)) = (pair(), pair());
    assert_eq!(phone.open(&pc.seal(&Message::Ping)), Err(LinkError::Sealed), "the same key saved, new keys each time");
}

#[test]
fn a_wrong_key_is_refused() {
    let (phone, challenge) = PhoneHandshake::start(Channel::Link, "phone-1", None);
    let (_, answer) = PcHandshake::answer(Channel::Link, &challenge, "phone-1", &saved("pc-1", [8; 32], true)).unwrap();
    let refusal = phone.finish(&answer, &[saved("pc-1", KEY, true)], never).err().unwrap();
    assert_eq!(refusal, Hand::refusal(codes::UNKNOWN_PC));
}

#[test]
fn a_proof_for_one_connection_is_none_for_the_others() {
    let pcs = [saved("pc-1", KEY, false)];
    for (at, meant) in [(Channel::Link, Channel::Data), (Channel::Data, Channel::Screen), (Channel::Screen, Channel::Link)] {
        let (phone, challenge) = PhoneHandshake::start(at, "phone-1", Some("123456"));
        let (_, answer) = PcHandshake::answer(meant, &challenge, "phone-1", &pcs[0]).unwrap();
        assert_eq!(phone.finish(&answer, &pcs, never).err().unwrap(), Hand::refusal(codes::BAD_PROOF));
        let (phone, challenge) = PhoneHandshake::start(at, "phone-1", Some("123456"));
        let (_, answer) = PcHandshake::answer_pin(meant, &challenge, None, "123456").unwrap();
        assert_eq!(phone.finish(&answer, &pcs, judged).err().unwrap(), Hand::refusal(codes::BAD_PIN));
    }
}

#[test]
fn an_answer_is_good_for_one_challenge_only() {
    let pcs = [saved("pc-1", KEY, true)];
    let (first, challenge) = PhoneHandshake::start(Channel::Link, "phone-1", None);
    let (_, answer) = PcHandshake::answer(Channel::Link, &challenge, "phone-1", &pcs[0]).unwrap();
    assert!(first.finish(&answer, &pcs, never).is_ok());
    let (second, _) = PhoneHandshake::start(Channel::Link, "phone-1", None);
    assert!(second.finish(&answer, &pcs, never).is_err());
}

#[test]
fn a_phone_without_the_key_is_found_out() {
    let (phone, challenge) = PhoneHandshake::start(Channel::Link, "phone-1", None);
    let pc = saved("pc-1", KEY, true);
    let (waiting, _) = PcHandshake::answer(Channel::Link, &challenge, "phone-1", &pc).unwrap();
    assert_eq!(waiting.finish(&Hand::Ok { proof: to_hex(&[0; 32]) }).err(), Some(LinkError::Impostor));
    // It sends the PC's own proof back.
    let (waiting, answer) = PcHandshake::answer(Channel::Link, &challenge, "phone-1", &pc).unwrap();
    let Hand::Open { proof, .. } = &answer else { panic!("an answer with new keys") };
    assert_eq!(waiting.finish(&Hand::Ok { proof: proof.clone() }).err(), Some(LinkError::Impostor));
    drop(phone);
}

#[test]
fn another_phone_at_the_address_is_refused() {
    let (_, challenge) = PhoneHandshake::start(Channel::Link, "phone-2", Some("123456"));
    assert!(PcHandshake::answer(Channel::Link, &challenge, "phone-1", &saved("pc-1", KEY, true)).is_err());
    assert!(PcHandshake::answer_pin(Channel::Link, &challenge, Some("phone-1"), "123456").is_err());
}

#[test]
fn the_right_pin_opens_a_connection_and_a_wrong_one_is_counted() {
    let try_pin = |pin: &str| {
        let (phone, challenge) = PhoneHandshake::start(Channel::Link, "phone-1", Some("123456"));
        let (pc, answer) = PcHandshake::answer_pin(Channel::Link, &challenge, Some("phone-1"), pin).unwrap();
        let said = serde_json::to_string(&(challenge, &answer)).unwrap();
        assert!(!said.contains(pin), "the PIN is nowhere in what crosses the network");
        let mut heard = None;
        let result = phone.finish(&answer, &[], |right| {
            heard = Some(right);
            judged(right)
        });
        (pc, result, heard)
    };
    let (pc, result, heard) = try_pin("123456");
    let mut proven = result.ok().unwrap();
    assert_eq!((proven.who, heard), (Who::Guest, Some(true)));
    let mut pc = pc.finish(&proven.reply).unwrap();
    assert_eq!(proven.session.open(&pc.seal(&Message::Ping)), Ok(Message::Ping));

    let (pc, result, heard) = try_pin("654321");
    let refusal = result.err().unwrap();
    assert_eq!((heard, &refusal), (Some(false), &Hand::refusal(codes::BAD_PIN)));
    assert_eq!(pc.finish(&refusal).err(), Some(LinkError::Refused(codes::BAD_PIN.into())));
}

#[test]
fn a_right_pin_after_too_many_wrong_ones_is_refused_too() {
    let (phone, challenge) = PhoneHandshake::start(Channel::Screen, "phone-1", Some("123456"));
    let (pc, answer) = PcHandshake::answer_pin(Channel::Screen, &challenge, None, "123456").unwrap();
    let locked = Hand::Error { code: codes::LOCKED.into(), retry_after: Some(15_000) };
    let refusal = phone.finish(&answer, &[], |_| Err(locked.clone())).err().unwrap();
    assert_eq!(pc.finish(&refusal).err(), Some(LinkError::Locked(15_000)));
}

#[test]
fn a_pin_is_of_no_use_where_none_is_taken() {
    let (_, challenge) = PhoneHandshake::start(Channel::Data, "phone-1", None);
    assert!(PcHandshake::answer_pin(Channel::Data, &challenge, None, "123456").is_err());
    // A PC that tries anyway.
    let (phone, _) = PhoneHandshake::start(Channel::Data, "phone-1", None);
    let (_, takes) = PhoneHandshake::start(Channel::Data, "phone-1", Some("123456"));
    let (_, answer) = PcHandshake::answer_pin(Channel::Data, &takes, None, "123456").unwrap();
    assert_eq!(phone.finish(&answer, &[], never).err().unwrap(), Hand::refusal(codes::UNKNOWN_PC));
}

#[test]
fn a_pair_where_one_side_is_older_still_links() {
    let (mut pc, mut phone) = {
        let (phone, challenge) = PhoneHandshake::start(Channel::Link, "phone-1", None);
        let pc = saved("pc-1", KEY, false);
        let (waiting, hello) = PcHandshake::answer(Channel::Link, &stripped(challenge), "phone-1", &pc).unwrap();
        let proven = phone.finish(&hello, &[pc], never).ok().unwrap();
        (waiting.finish(&proven.reply).unwrap(), proven.session)
    };
    assert!(!pc.is_fresh() && !phone.is_fresh());
    assert_eq!(phone.open(&pc.seal(&Message::Ping)), Ok(Message::Ping));
    assert_eq!(pc.open(&phone.seal(&Message::Pong)), Ok(Message::Pong));
}

#[test]
fn nobody_in_between_can_talk_an_updated_pair_into_the_old_way() {
    let (phone, challenge) = PhoneHandshake::start(Channel::Link, "phone-1", Some("123456"));
    let challenge = stripped(challenge);
    let pc = saved("pc-1", KEY, true);
    assert_eq!(PcHandshake::answer(Channel::Link, &challenge, "phone-1", &pc).err(), Some(LinkError::Outdated));
    assert_eq!(PcHandshake::answer_pin(Channel::Link, &challenge, None, "123456").err(), Some(LinkError::Outdated));
    // Nor is there an old way to watch the screen.
    let unsure = saved("pc-1", KEY, false);
    assert_eq!(PcHandshake::answer(Channel::Screen, &challenge, "phone-1", &unsure).err(), Some(LinkError::Outdated));
    let (_, hello) = PcHandshake::answer(Channel::Link, &challenge, "phone-1", &unsure).unwrap();
    assert_eq!(phone.finish(&hello, &[pc], never).err().unwrap(), Hand::refusal(codes::VERSION));
}

#[test]
fn a_pin_in_the_open_is_refused() {
    let pair: Hand = serde_json::from_str(r#"{"type":"pair","v":1,"pin":"123456","pc":"pc-1","name":"Desk"}"#).unwrap();
    let (phone, _) = PhoneHandshake::start(Channel::Link, "phone-1", Some("123456"));
    assert_eq!(phone.finish(&pair, &[], never).err().unwrap(), Hand::refusal(codes::VERSION));
}

#[test]
fn hands_read_as_documented() {
    let there_and_back = |hand: Hand, json: &str| {
        assert_eq!(serde_json::to_string(&hand).unwrap(), json);
        assert_eq!(serde_json::from_str::<Hand>(json).unwrap(), hand);
    };
    let fresh = |pin: Option<&str>| Some(Fresh { share: "ab".into(), pin: pin.map(Into::into) });
    let challenge = |fresh| Hand::Challenge { v: 1, phone: "p".into(), nonce: "00".into(), fresh };
    there_and_back(challenge(None), r#"{"type":"challenge","v":1,"phone":"p","nonce":"00"}"#);
    there_and_back(challenge(fresh(Some("cd"))), r#"{"type":"challenge","v":1,"phone":"p","nonce":"00","fresh":{"share":"ab","pin":"cd"}}"#);
    let open = |by| Hand::Open { v: 2, share: "ab".into(), by, proof: "ef".into() };
    there_and_back(open(By::Key("01".into())), r#"{"type":"open","v":2,"share":"ab","by":{"key":"01"},"proof":"ef"}"#);
    there_and_back(open(By::Pin("02".into())), r#"{"type":"open","v":2,"share":"ab","by":{"pin":"02"},"proof":"ef"}"#);
    there_and_back(Hand::refusal(codes::UNKNOWN_PC), r#"{"type":"error","code":"unknown-pc"}"#);
    let locked = Hand::Error { code: codes::LOCKED.into(), retry_after: Some(60_000) };
    there_and_back(locked, r#"{"type":"error","code":"locked","retry_after":60000}"#);
}
