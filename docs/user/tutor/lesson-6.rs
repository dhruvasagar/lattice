// # Lesson 6: Code-Aware Editing
//
// This lesson is a Rust file, and lattice reads it the way it reads your
// code: as a syntax tree. That gives you text objects that know what a
// function, an argument or a comment is, so you can act on one in three keys
// however long it is.
//
// The prose is in comments; the practice text is real code.
//
// Press <C-j> to start.
//
// ---

// ## 6.1 A Function — af
//
// `af` is "a function": its signature and its body, wherever the cursor is
// inside it. Like every text object, it works with every operator:
//
//     daf   delete the function
//     yaf   copy it
//     vaf   select it
//
// The same goes for every language lattice has a grammar for: no setup.
//
// Exercise: Delete the function `delete_me`. Get inside it with `jj`, then
// press `daf`.
//
// ---> Delete the function delete_me with daf:

fn keep_me() {}

fn delete_me() {
    println!("bye");
}

// ---

// ## 6.2 Inside an Argument — ia
//
// An `i` object is the inside of a thing, an `a` object the thing with what
// surrounds it. `ia` is one argument alone, without its comma, so `cia`
// rewrites it in place. (`if` is a function's body; in Rust it takes the
// braces too.)
//
// Exercise: `factor` should be an `f64`. Get onto it (`f,` then `w`), press
// `cia`, type `factor: f64`, and `<Esc>`.
//
// ---> Change the factor argument with cia:

fn scale(x: f64, factor: f32) -> f64 {
    x * factor as f64
}

// ---

// ## 6.3 An Argument — aa
//
// `aa` is one argument with the comma that goes with it, so `daa` leaves the
// list tidy.
//
// Exercise: `unused` is not used. Get onto it (`fu` finds the u), then press
// `daa`.
//
// ---> Delete the unused argument with daa:

fn greet(name: &str, unused: u32, loud: bool) {}

// ---

// ## 6.4 A Comment — aC
//
// `aC` is a whole run of comment lines, however many there are.
//
//     af  if    a function        ac  ic    a struct, enum, trait or impl
//     aa  ia    an argument       al  il    a loop
//     aC  iC    a comment
//
// Exercise: Delete the stale comment, all three lines, with `daC`.
//
// ---> Delete the comment with daC:

// TODO: this comment is out of date.
// It runs over
// three lines.
fn tidy() {}

// ---

// ## 6.5 Narrowing — zn
//
// Narrowing shows one part of a file as if it were the whole of it. You have
// been using it all along: each section of this tutor is a narrow view of the
// lesson file. `:widen` shows the whole lesson, and `<C-j>` narrows to the
// next section.
//
// `zn` is the narrow operator, so it takes any motion or text object:
//
//     znaf   narrow to the function under the cursor
//     znip   narrow to the paragraph
//     :widen back to the whole file
//
// Edits in a narrow view go straight to the file. Try `znaf` in your own code.
//
// ---

// ## 6.6 Folds — za, zM, zR
//
// A fold hides a body and leaves its first line showing. In code, folds come
// from the syntax tree, so every function and block can fold.
//
//     za   open or close the fold under the cursor
//     zM   close every fold        zR   open every fold
//     zj   next fold               zk   previous fold
//
// Motions treat a closed fold as one line, so `dd` on it deletes the whole
// function. Try `zM` in your own code to see a file as a list of its parts.
//
// ---

// ## 6.7 Soft Wrap — :set wrap
//
// Long lines scroll sideways until you turn on soft wrap. Wrapping only
// changes how a line is shown: the file still has one line, shown on several
// rows. `j` and `k` move by line; `gj` and `gk` move one row at a time.
//
// Exercise: Turn on soft wrap. The long line below then fits the window.
//
// ---> Run :set wrap  to wrap long lines.

const LONG: &str = "a line long enough that, without soft wrap, you would have to scroll sideways to read the end of it";

// ---

// ## 6.8 And Off Again — :set nowrap
//
// Exercise: Turn soft wrap off again with `:set nowrap`.
//
// ---> Run :set nowrap  to turn soft wrap off.

const LONGER: &str = "and back to scrolling sideways, which is what you want for code that lines up in columns";

// ---

// ## Summary
//
//     af if   function      aa ia   argument      aC iC   comment
//     ac ic   type          al il   loop
//     zn      narrow (znaf, znip), :widen
//     za zM zR zj zk        folds
//     :set wrap, gj gk      soft wrap
//
// Press <CR> on the lesson card for lesson 7: making lattice yours.
