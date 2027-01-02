//! Port identity is a hint to the operator, never a trigger to open hardware.
//! A device with the same display name could still be a different controller.
use super::*;

#[derive(Default)]
pub(super) struct Recovery {
    input: Option<String>,
    output: Option<String>,
}

impl Recovery {
    fn port_mut(&mut self, input: bool) -> &mut Option<String> {
        if input {
            &mut self.input
        } else {
            &mut self.output
        }
    }
    fn observe(&mut self, input: bool, active: Option<&str>, ports: &[String]) {
        if let Some(name) = active {
            *self.port_mut(input) = (!ports.iter().any(|p| p == name)).then(|| name.to_owned());
        }
    }
}

impl Banks {
    pub(in crate::gpui_app) fn monitor_midi_ports(
        &mut self,
        host: &RealMidiHost,
        inputs: &[String],
        outputs: &[String],
    ) {
        self.recovery
            .observe(true, host.active_input_name(), inputs);
        self.recovery
            .observe(false, host.active_output_name(), outputs);
    }
    pub(in crate::gpui_app) fn reconnected(&mut self, input: bool) {
        *self.recovery.port_mut(input) = None;
    }
    pub(in crate::gpui_app) fn missing_controller(&self, input: bool) -> Option<&str> {
        if input {
            self.recovery.input.as_deref()
        } else {
            self.recovery.output.as_deref()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_a_successful_manual_connection_clears_the_last_lost_name() {
        let mut b = Banks::default();
        b.recovery.observe(true, Some("pads"), &["mixer".into()]);
        b.recovery.observe(false, Some("lights"), &[]);
        assert_eq!(b.missing_controller(true), Some("pads"));
        b.recovery.observe(true, None, &["pads".into()]);
        assert_eq!(b.missing_controller(true), Some("pads"));
        b.reconnected(true);
        assert_eq!(b.missing_controller(true), None);
        assert_eq!(b.missing_controller(false), Some("lights"));
    }
}
