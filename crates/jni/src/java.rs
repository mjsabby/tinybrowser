//! The part of the Java Native Interface that is needed here.
//!
//! An environment is a pointer to a table of functions, whose places are fixed by the
//! specification of the interface.

use std::ffi::{CStr, c_char, c_void};
use std::ptr::{null, null_mut};

pub type Object = *mut c_void;
type Method = *mut c_void;
type Table = *const *const c_void;

/// An argument of a call. All of them take 8 bytes.
#[repr(C)]
#[derive(Clone, Copy)]
pub union Argument {
    pub int: i32,
    pub long: i64,
    pub object: Object,
}

/// The environment of the current thread.
#[derive(Clone, Copy)]
#[repr(transparent)]
pub struct Env(*mut Table);

/// The virtual machine, which can be used on any thread.
#[derive(Clone, Copy)]
pub struct Machine(*mut Table);

// SAFETY: The specification says so.
unsafe impl Send for Machine {}
// SAFETY: As above.
unsafe impl Sync for Machine {}

const VERSION: i32 = 0x0001_0006;

/// Gets a function from a table by its place and gives it its type. This is right as long as
/// the place and the type are those of the specification.
macro_rules! function {
    ($table:expr, $place:literal, fn($($a:ty),*) $(-> $r:ty)?) => {
        std::mem::transmute::<*const c_void, unsafe extern "system" fn($($a),*) $(-> $r)?>(*(*$table).add($place))
    };
}

impl Env {
    /// Forgets an exception. Returns whether there was one.
    pub fn clear_exception(self) -> bool {
        // SAFETY: These can be called at any time.
        unsafe {
            if function!(self.0, 228, fn(Env) -> u8)(self) == 0 {
                return false;
            }
            function!(self.0, 16, fn(Env))(self);
            function!(self.0, 17, fn(Env))(self);
        }
        true
    }

    /// # Safety
    /// `array` is a `byte[]` or null.
    pub unsafe fn bytes(self, array: Object) -> Vec<u8> {
        if array.is_null() {
            return Vec::new();
        }
        // SAFETY: The buffer has the size of the array.
        unsafe {
            let n = function!(self.0, 171, fn(Env, Object) -> i32)(self, array);
            let mut out = vec![0u8; n.max(0) as usize];
            function!(self.0, 200, fn(Env, Object, i32, i32, *mut u8))(self, array, 0, n, out.as_mut_ptr());
            out
        }
    }

    /// Makes a `byte[]`; null if there is no memory for it.
    pub fn array(self, bytes: &[u8]) -> Object {
        let Ok(n) = i32::try_from(bytes.len()) else { return null_mut() };
        // SAFETY: The array has the size of `bytes`.
        unsafe {
            let a = function!(self.0, 176, fn(Env, i32) -> Object)(self, n);
            if a.is_null() {
                self.clear_exception();
            } else {
                function!(self.0, 208, fn(Env, Object, i32, i32, *const u8))(self, a, 0, n, bytes.as_ptr());
            }
            a
        }
    }

    /// Lets go of an object that Java has handed out. Those that a native function was called
    /// with go away by themselves; others would pile up on threads that never return.
    ///
    /// # Safety
    /// `o` is null or a local reference that is not used any more.
    pub unsafe fn release(self, o: Object) {
        // SAFETY: Promised by the caller.
        unsafe { function!(self.0, 23, fn(Env, Object))(self, o) }
    }

    /// The memory of a direct buffer.
    ///
    /// # Safety
    /// `buffer` is a buffer or null.
    pub unsafe fn buffer(self, buffer: Object) -> Option<(*mut u8, usize)> {
        if buffer.is_null() {
            return None;
        }
        // SAFETY: Promised by the caller.
        unsafe {
            let p = function!(self.0, 230, fn(Env, Object) -> *mut u8)(self, buffer);
            let n = function!(self.0, 231, fn(Env, Object) -> i64)(self, buffer);
            usize::try_from(n).ok().filter(|_| !p.is_null()).map(|n| (p, n))
        }
    }

    pub fn machine(self) -> Machine {
        let mut m = null_mut();
        // SAFETY: There is space for the answer.
        unsafe { function!(self.0, 219, fn(Env, *mut *mut Table) -> i32)(self, &mut m) };
        Machine(m)
    }

    /// # Safety
    /// `class_of` is an object with this method.
    unsafe fn method(self, class_of: Object, name: &CStr, kind: &CStr) -> Method {
        // SAFETY: Promised by the caller.
        unsafe {
            let class = function!(self.0, 31, fn(Env, Object) -> Object)(self, class_of);
            let find = function!(self.0, 33, fn(Env, Object, *const c_char, *const c_char) -> Method);
            let m = find(self, class, name.as_ptr(), kind.as_ptr());
            self.release(class);
            self.clear_exception();
            m
        }
    }
}

thread_local! {
    static ATTACHED: Attached = const { Attached(std::cell::Cell::new(null_mut())) };
}

/// A thread that has been made known to Java. It has to say goodbye.
struct Attached(std::cell::Cell<*mut Table>);

impl Drop for Attached {
    fn drop(&mut self) {
        let m = self.0.get();
        if !m.is_null() {
            // SAFETY: This thread was attached by `Machine::env`.
            unsafe { function!(m, 5, fn(Machine) -> i32)(Machine(m)) };
        }
    }
}

impl Machine {
    /// The environment of this thread, whichever it is.
    pub fn env(self) -> Option<Env> {
        let mut env: *mut Table = null_mut();
        // SAFETY: There is space for the answer.
        unsafe {
            if function!(self.0, 6, fn(Machine, *mut *mut Table, i32) -> i32)(self, &mut env, VERSION) == 0 {
                return Some(Env(env));
            }
            if function!(self.0, 4, fn(Machine, *mut *mut Table, *const c_void) -> i32)(self, &mut env, null()) != 0 {
                return None;
            }
        }
        let _ = ATTACHED.try_with(|a| a.0.set(self.0));
        Some(Env(env))
    }
}

/// The Java object that a view tells what happens: an `org.tinybrowser.Engine`.
pub struct Peer {
    machine: Machine,
    object: Object,
    wake: Method,
    load: Method,
    call: Method,
}

// SAFETY: A global reference and numbers of methods can be used on any thread.
unsafe impl Send for Peer {}
// SAFETY: As above.
unsafe impl Sync for Peer {}

impl Peer {
    /// # Safety
    /// `object` is an `org.tinybrowser.Engine`.
    pub unsafe fn new(env: Env, object: Object) -> Peer {
        // SAFETY: Promised by the caller; `Engine` has these methods.
        unsafe {
            Peer {
                machine: env.machine(),
                object: function!(env.0, 21, fn(Env, Object) -> Object)(env, object),
                wake: env.method(object, c"onWake", c"()V"),
                load: env.method(object, c"onLoad", c"([BJ)Z"),
                call: env.method(object, c"onCall", c"(I[BJ)[B"),
            }
        }
    }

    pub fn wake(&self) {
        let Some(env) = self.machine.env().filter(|_| !self.wake.is_null()) else { return };
        // SAFETY: The method belongs to the object and has no arguments.
        unsafe { function!(env.0, 63, fn(Env, Object, Method, *const Argument))(env, self.object, self.wake, null()) };
        env.clear_exception();
    }

    /// Offers a request. Returns whether Java takes it together with the reply.
    pub fn load(&self, request: &[u8], reply: i64) -> bool {
        let Some(env) = self.machine.env().filter(|_| !self.load.is_null()) else { return false };
        let array = env.array(request);
        let args = [Argument { object: array }, Argument { long: reply }];
        // SAFETY: The arguments are those of the method.
        let taken = unsafe {
            let call = function!(env.0, 39, fn(Env, Object, Method, *const Argument) -> u8);
            let taken = call(env, self.object, self.load, args.as_ptr()) != 0;
            env.release(array);
            taken
        };
        !env.clear_exception() && taken
    }

    /// Calls a function for scripts. Returns nothing if it has none or has failed.
    pub fn call(&self, function: i32, arguments: &[u8], answer: i64) -> Option<Vec<u8>> {
        let env = self.machine.env().filter(|_| !self.call.is_null())?;
        let array = env.array(arguments);
        let args = [Argument { int: function }, Argument { object: array }, Argument { long: answer }];
        // SAFETY: The arguments are those of the method, and it returns a `byte[]` or null.
        let result = unsafe {
            let call = function!(env.0, 36, fn(Env, Object, Method, *const Argument) -> Object);
            let result = call(env, self.object, self.call, args.as_ptr());
            env.release(array);
            result
        };
        if env.clear_exception() || result.is_null() {
            return None;
        }
        // SAFETY: As above.
        unsafe {
            let bytes = env.bytes(result);
            env.release(result);
            Some(bytes)
        }
    }
}

impl Drop for Peer {
    fn drop(&mut self) {
        if let Some(env) = self.machine.env() {
            // SAFETY: The reference was made in `new`.
            unsafe { function!(env.0, 22, fn(Env, Object))(env, self.object) };
        }
    }
}
