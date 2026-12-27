//! The runner's protocol: every message comes back as it went, and nothing else is a message.

use mainsheet_ipc::run::{Allowance, Answer, ERRORS, End, Order};
use mainsheet_ipc::{FRAME, Reply, Request};
use proptest::prelude::*;

fn answers() -> Vec<Answer> {
    let last = u8::try_from(ERRORS.len() - 1).unwrap_or(0);
    let ends = [
        End::Finished,
        End::Error(0),
        End::Error(last),
        End::PageWork,
        End::Decoding,
        End::DocumentWork,
        End::PageFull,
        End::NoMemory,
        End::NotThisFormat,
    ];
    let mut all = vec![
        Answer::Ready { fds: 7 },
        Answer::Size { width_milli: 612_000, height_milli: u32::MAX },
        Answer::NotYet,
        Answer::Page { length: 1 },
    ];
    all.extend(ends.map(Answer::End));
    all
}

#[test]
fn messages_come_back_as_they_went() {
    for answer in answers() {
        let frame = answer.encode();
        assert_eq!(Answer::decode(&frame), Ok(answer));
        // None of them is a message of the other protocol, nor one that goes the other way.
        assert!(Reply::decode(&frame).is_err() && Request::decode(&frame).is_err());
        assert!(Order::decode(&frame).is_err());
    }
    for order in
        [Order::Go(Allowance::Reading), Order::Go(Allowance::Brief), Order::On, Order::Quit]
    {
        let frame = order.encode();
        assert_eq!(Order::decode(&frame), Ok(order));
        assert!(Reply::decode(&frame).is_err() && Request::decode(&frame).is_err());
        assert!(Answer::decode(&frame).is_err());
    }
    let unknown = Answer::End(End::Error(u8::try_from(ERRORS.len()).unwrap()));
    assert!(Answer::decode(&unknown.encode()).is_err(), "an error without a name");
}

proptest! {
    /// Each message has one form: whatever is taken for one is written back the same.
    #[test]
    fn a_frame_is_taken_whole_or_refused(
        message in proptest::sample::select(answers()),
        at in 0..FRAME,
        byte in any::<u8>(),
        noise in any::<[u8; FRAME]>(),
    ) {
        let mut frame = message.encode();
        frame[at] = byte;
        for frame in [frame, noise] {
            if let Ok(answer) = Answer::decode(&frame) {
                prop_assert_eq!(answer.encode(), frame);
            }
            if let Ok(order) = Order::decode(&frame) {
                prop_assert_eq!(order.encode(), frame);
            }
        }
    }
}
