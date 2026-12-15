//! Waking a sleeping computer of the fleet (`pace_cli::wake`): the
//! fleet's computers that are awake on its network send the wake packet,
//! and so does this device when it is on that network and its system lets
//! it (a phone never is: iOS keeps raw broadcasts from apps).
//!
//! Nothing to draw: the effects say who was asked, then whether it
//! answered.

use crate::{
    Device,
    flow::{Effect, Flow, Out, Problem, Screen, Steps, Tone},
    runtime,
};
use pace_cli::wake::{DEFAULT_WAIT, Woke, seconds};
use std::sync::Arc;

struct Wake;

impl Steps for Wake {
    fn screen(&self, _device: &Arc<Device>) -> Screen {
        Screen::default()
    }
    fn press(&mut self, _id: &str, _out: &mut Out<Self>) {}
}

pub(super) fn start(device: Arc<Device>, computer: String) -> Arc<Flow> {
    Flow::begin(device, Wake, |_, out| {
        // One notice for the whole wake: each says what is so now, in
        // the place of the one before.
        let key = format!("wake:{computer}");
        out.notice_as(Tone::Working, format!("Waking {computer}"), "", &key);
        out.work(move |device, later| {
            let asked = later.clone();
            let name = computer.clone();
            let woke = runtime().block_on(pace_cli::wake::wake(
                &device.paths(),
                &computer,
                device.resolver(),
                DEFAULT_WAIT,
                move |news| {
                    let sentence = news.sentence();
                    asked.then(|_, out| {
                        out.notice_as(
                            Tone::Working,
                            format!("Waking {name}"),
                            sentence,
                            &format!("wake:{name}"),
                        )
                    });
                },
            ));
            let member = &computer;
            let result = match woke {
                Ok(Woke::AlreadyAwake) => Ok(format!("{member} is awake already: it answered.")),
                Ok(Woke::Answered(after)) => {
                    Ok(format!("{member} answered after {}.", seconds(after)))
                }
                Ok(Woke::NoAnswer(waited)) => Err(Problem::new(
                    format!("{member} didn't wake"),
                    pace_cli::wake::no_answer_words(waited),
                )),
                Err(e) => Err(device.problem(format!("Couldn't wake {member}"), &e)),
            };
            later.then(|_, out| {
                match result {
                    Ok(said) => out.notice_as(
                        Tone::Live,
                        format!("{computer} is awake"),
                        said,
                        &format!("wake:{computer}"),
                    ),
                    Err(problem) => {
                        out.effect(Effect::Withdraw {
                            key: format!("wake:{computer}"),
                        });
                        out.effect(problem.notice());
                    }
                }
                out.effect(Effect::Reload);
                out.finish();
            });
        });
    })
}
