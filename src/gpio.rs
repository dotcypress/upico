use crate::*;
use std::time::Duration;

pub struct Gpio {
    pins: backend::Pins,
}

impl Gpio {
    pub fn try_new() -> Result<Gpio, io::Error> {
        let mut outputs = vec![
            (platform::PIN_PICO_RUN, true),
            (platform::PIN_PICO_BOOT, true),
            (platform::PIN_USB_EN, false),
            (platform::PIN_VDD_EN, false),
        ];
        if platform::AUX_SWITCH {
            outputs.push((platform::PIN_AUX_EN, false));
        }
        let inputs = if platform::OCP_REPORTING {
            vec![
                platform::PIN_AUX_OCP,
                platform::PIN_VDD_OCP,
                platform::PIN_USB_OCP,
            ]
        } else {
            vec![]
        };
        let pins = backend::Pins::open(&outputs, &inputs)?;
        Ok(Self { pins })
    }

    pub fn reset_pico(&mut self, boot: bool) -> Result<(), io::Error> {
        self.pins.set(platform::PIN_VDD_EN, true)?;
        self.pins.set(platform::PIN_PICO_RUN, false)?;
        self.pins.set(platform::PIN_PICO_BOOT, !boot)?;
        thread::sleep(Duration::from_millis(200));
        self.pins.set(platform::PIN_VDD_EN, false)?;
        self.pins.set(platform::PIN_PICO_RUN, true)?;
        if boot {
            thread::sleep(Duration::from_millis(100));
            self.pins.set(platform::PIN_PICO_BOOT, true)?;
        }
        Ok(())
    }

    pub fn set_power_enabled(&mut self, line: PowerLine, enabled: bool) -> Result<(), io::Error> {
        match line {
            PowerLine::Vdd => self.pins.set(platform::PIN_VDD_EN, !enabled),
            PowerLine::Usb => self.pins.set(platform::PIN_USB_EN, !enabled),
            PowerLine::Aux if platform::AUX_SWITCH => self.pins.set(platform::PIN_AUX_EN, !enabled),
            _ => Ok(()),
        }
    }

    pub fn power_cycle(&mut self, line: PowerLine) -> Result<(), io::Error> {
        self.set_power_enabled(line, false)?;
        thread::sleep(Duration::from_millis(100));
        self.set_power_enabled(line, true)
    }

    pub fn power_report(&mut self) -> Result<PowerReport, io::Error> {
        Ok(PowerReport {
            aux: PowerState {
                on: platform::AUX_SWITCH && !self.pins.get(platform::PIN_AUX_EN)?,
                ocp: self.ocp(platform::PIN_AUX_OCP)?,
            },
            vdd: PowerState {
                on: !self.pins.get(platform::PIN_VDD_EN)?,
                ocp: self.ocp(platform::PIN_VDD_OCP)?,
            },
            usb: PowerState {
                on: !self.pins.get(platform::PIN_USB_EN)?,
                ocp: self.ocp(platform::PIN_USB_OCP)?,
            },
        })
    }

    /// Overcurrent flags are active low. Only read when the platform wires them up.
    fn ocp(&self, pin: usize) -> Result<bool, io::Error> {
        if platform::OCP_REPORTING {
            Ok(!self.pins.get(pin)?)
        } else {
            Ok(false)
        }
    }
}

/// Linux GPIO character device backend (CM5, and CM4 without WiringPi).
/// The lines stay requested for as long as the service runs.
#[cfg(feature = "cdev")]
mod backend {
    use crate::*;
    use gpiocdev::line::{Offset, Value};
    use gpiocdev::{Chip, Request};

    pub struct Pins {
        req: Request,
    }

    fn to_io(err: gpiocdev::Error) -> io::Error {
        io::Error::other(err)
    }

    fn find_chip(label: &str) -> Result<std::path::PathBuf, io::Error> {
        for path in gpiocdev::chip::chips().map_err(to_io)? {
            let info = Chip::from_path(&path)
                .and_then(|chip| chip.info())
                .map_err(to_io)?;
            if info.label == label {
                return Ok(path);
            }
        }
        Err(io::Error::new(
            io::ErrorKind::NotFound,
            format!("gpiochip \"{label}\" not found"),
        ))
    }

    fn value(state: bool) -> Value {
        if state {
            Value::Active
        } else {
            Value::Inactive
        }
    }

    impl Pins {
        pub fn open(outputs: &[(usize, bool)], inputs: &[usize]) -> Result<Pins, io::Error> {
            let chip = find_chip(platform::GPIO_CHIP_LABEL)?;
            let mut builder = Request::builder();
            builder.on_chip(chip).with_consumer("upico");
            for &(pin, state) in outputs {
                builder.with_line(pin as Offset).as_output(value(state));
            }
            for &pin in inputs {
                builder.with_line(pin as Offset).as_input();
            }
            let req = builder.request().map_err(to_io)?;
            Ok(Pins { req })
        }

        pub fn set(&mut self, pin: usize, state: bool) -> Result<(), io::Error> {
            self.req
                .set_value(pin as Offset, value(state))
                .map_err(to_io)
        }

        pub fn get(&self, pin: usize) -> Result<bool, io::Error> {
            let val = self.req.value(pin as Offset).map_err(to_io)?;
            Ok(val == Value::Active)
        }
    }
}

/// Legacy backend: shells out to the WiringPi `gpio` utility.
#[cfg(not(feature = "cdev"))]
mod backend {
    use crate::*;

    pub struct Pins;

    impl Pins {
        pub fn open(outputs: &[(usize, bool)], inputs: &[usize]) -> Result<Pins, io::Error> {
            let mut pins = Pins;
            for &(pin, state) in outputs {
                gpio(&["mode", &pin.to_string(), "out"])?;
                pins.set(pin, state)?;
            }
            for &pin in inputs {
                gpio(&["mode", &pin.to_string(), "in"])?;
            }
            Ok(pins)
        }

        pub fn set(&mut self, pin: usize, state: bool) -> Result<(), io::Error> {
            gpio(&["write", &pin.to_string(), if state { "1" } else { "0" }])?;
            Ok(())
        }

        pub fn get(&self, pin: usize) -> Result<bool, io::Error> {
            let stdout = gpio(&["read", &pin.to_string()])?;
            Ok(!stdout.is_empty() && stdout[0] == b'1')
        }
    }

    fn gpio(args: &[&str]) -> Result<Vec<u8>, io::Error> {
        Ok(process::Command::new("gpio")
            .args(args)
            .stdout(process::Stdio::piped())
            .output()?
            .stdout)
    }
}
