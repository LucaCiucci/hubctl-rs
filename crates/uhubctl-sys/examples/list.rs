use std::ffi::CStr;

use uhubctl_sys::*;

fn main() {
    println!("Listing hubs...");
    let r = unsafe { uhubctl_sys::uhubctl_list_hubs(std::ptr::null_mut(), Some(cb)) };
    if r != 0 {
        eprintln!("Error listing hubs: 0x{r:0x} ({r})");
    }
    println!("Done.");
}

unsafe extern "C" fn cb(_: *mut std::ffi::c_void, b: *const uhubctl_hub_info) {
    assert_ne!(b, std::ptr::null());
    let hub = unsafe { &*b };
    let loc = unsafe { CStr::from_ptr(hub.location) }.to_string_lossy();
    let desc = unsafe { CStr::from_ptr(hub.description) }.to_string_lossy();
    println!("- hub: {loc}\t{desc:?}");
}
