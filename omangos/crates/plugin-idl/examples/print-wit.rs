//! Prints the generated WIT for the current contract to stdout (eyeball/debug helper).
fn main() {
    print!("{}", plugin_idl::wit::render(&plugin_idl::contract::v1()));
}
