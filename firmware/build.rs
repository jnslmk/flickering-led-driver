fn main() {
    // The HAL provides its own `_start` and runtime; tell the linker
    // not to pull in the host C runtime.
    println!("cargo:rustc-link-arg-bins=-Tlinkall.x");
    println!("cargo:rustc-link-arg-bins=-nostartfiles");
}
