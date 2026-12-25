//! The functions of expressions, and what to write in the place of others.

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Function {
    Abs,
    Re,
    Im,
    PhaseDeg,
    UnwrappedPhaseDeg,
    Db10,
    Db20,
    Sqrt,
    Exp,
    Ln,
    Log10,
    Min,
    Max,
    Deriv,
    Integ,
}

const FUNCTIONS: [(Function, &str); 15] = [
    (Function::Abs, "abs"),
    (Function::Re, "re"),
    (Function::Im, "im"),
    (Function::PhaseDeg, "phase_deg"),
    (Function::UnwrappedPhaseDeg, "unwrapped_phase_deg"),
    (Function::Db10, "db10"),
    (Function::Db20, "db20"),
    (Function::Sqrt, "sqrt"),
    (Function::Exp, "exp"),
    (Function::Ln, "ln"),
    (Function::Log10, "log10"),
    (Function::Min, "min"),
    (Function::Max, "max"),
    (Function::Deriv, "deriv"),
    (Function::Integ, "integ"),
];

impl Function {
    /// The function with a name in lower case.
    pub(crate) fn named(name: &str) -> Option<Self> {
        FUNCTIONS.iter().find(|(_, known)| *known == name).map(|(function, _)| *function)
    }

    pub(crate) fn name(self) -> &'static str {
        FUNCTIONS.iter().find(|(function, _)| *function == self).map_or("", |(_, name)| name)
    }

    pub(crate) fn arguments(self) -> usize {
        if matches!(self, Self::Min | Self::Max) { 2 } else { 1 }
    }

    /// Whether a value depends on other samples than its own.
    pub(crate) fn needs_all_samples(self) -> bool {
        matches!(self, Self::UnwrappedPhaseDeg | Self::Deriv | Self::Integ)
    }
}

/// What to say about a function that there is not. `name` is in lower case.
pub(super) fn instead_of(name: &str) -> String {
    let known = match name {
        "log" | "lg" => "it is a logarithm to base e for some and to base 10 for others. Write ln(x) or log10(x)",
        "db" | "vdb" | "idb" => "write db20(x) for voltages, currents and ratios of them, and db10(x) for powers",
        "phase" | "ph" | "cph" | "arg" | "angle" | "vp" | "ip" | "phase_rad" => {
            "write phase_deg(x), from -180 to 180 degrees, or unwrapped_phase_deg(x), which does not jump there"
        }
        "mag" | "magnitude" | "vm" => "write abs(x)",
        "real" | "vr" | "ir" => "write re(x)",
        "imag" | "imaginary" | "vi" | "ii" => "write im(x)",
        "derivative" | "ddt" | "diff" => "write deriv(x), the derivative over the sweep",
        "integral" | "idt" | "integrate" => "write integ(x), the integral from the start of the sweep",
        "ln10" | "log2" => "write ln(x) or log10(x)",
        "pow" | "pwr" => "write a^b",
        _ => {
            let names = FUNCTIONS.map(|(_, name)| name).join(", ");
            return format!("the functions are {names}. If this is the name of a signal, put it in single quotes");
        }
    };
    known.to_owned()
}
