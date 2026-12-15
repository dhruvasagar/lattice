# Lesson 2: The Grammar

Lesson 1 covered the basics: modes, movement, delete, yank, change, undo.

Lesson 2 is about the grammar that makes vim feel like a language. Once you
understand the grammar, commands you have never seen before make sense at a
glance.

---

## 2.1 The Grammar — `[register] [count] operator [count] motion`

Every editing command in Normal mode follows one formula:

```
[register] [count] OPERATOR [count] MOTION / TEXT-OBJECT
```

The parts in `[brackets]` are optional. Here is the grammar in action:

```
d  w      delete a word forward        (operator + motion)
3  d  w   delete three words forward   (count + operator + motion)
d  3  w   same thing                   (count on the motion instead)
d  i  w   delete inner word            (operator + text object)
c  i  "   change text inside quotes    (operator + text object)
```

The insight: you do not memorise combinations. You memorise operators and
motions independently, then combine them freely.

**Exercise:** Put the cursor on the word "quick" and type `d i w` to
delete it.

---> Delete "quick" with d i w:

The quick brown fox jumps over the lazy dog.

---

## 2.2 The Operators

The core operators:

```
d   delete (and keep it for pasting)
y   yank (copy)
c   change (delete, then Insert mode)
>   indent right
<   indent left
=   re-indent by the language's rules
g~  toggle case
gU  uppercase
gu  lowercase
```

Each one takes any motion or text object. Learn the operators once, the
motions once, and every pairing works.

**Exercise:** Uppercase the word `wrong`: get onto it, then `gUiw`.

---> Uppercase "wrong":

The wrong word stands out.

---

## 2.3 Doubled Operators — whole lines

An operator typed twice acts on the whole line:

```
dd   delete the line
yy   yank the line
cc   change the line
>>   indent the line
gUU  uppercase the line
```

**Exercise:** Shout this line: uppercase all of it with `gUU`.

---> Shout this line:

nobody can hear me

---

## 2.4 Text Objects — inside quotes

A text object is a thing to act on, wherever the cursor is inside it:

```
i DELIMITER   inner: without the delimiters
a DELIMITER   around: with the delimiters
```

```
iw  aw   a word          i"  a"   "..."
iW  aW   a WORD          i'  a'   '...'
is  as   a sentence      i(  a(   (...)
ip  ap   a paragraph     i{  a{   {...}
it  at   <tag>...</tag>  i[  a[   [...]
```

**Exercise:** Change the quoted phrase to anything you like. Get inside the
quotes (`f"` jumps to the first one), press `ci"`, type, and `<Esc>`.

---> Change the quoted phrase:

She said "replace this entire phrase" to nobody.

---

## 2.5 Text Objects — around brackets

`a` takes the delimiters too, so `da(` removes a whole call's arguments,
parentheses and all.

**Exercise:** Delete the arguments of `compute`, parentheses included.

---> Delete the call's arguments:

result = compute(some, arguments, here) + offset;

---

## 2.6 Text Objects — paragraphs

A paragraph is a run of lines between blank lines. `ip` is one, wherever the
cursor is in it, and `ap` takes the blank line after it too. `}` and `{` jump
to the next and previous blank line.

**Exercise:** Delete the first paragraph, both lines of it, with `dip`.

---> Delete the first paragraph:

Delete this paragraph.
All of it.

Keep this one.

---

## 2.7 Counts

A count multiplies what follows it:

```
3dw    delete three words
5j     move down five lines
2yy    yank two lines
```

A count before the operator and one before the motion multiply together:
`2d3w` deletes six words.

**Exercise:** Delete the first three words at once.

---> Delete three words at once:

one two three four five six remaining.

---

## 2.8 The Dot — repeat the last change

`.` repeats your last change as one unit: operator, count and motion, exactly
as you typed them. Make the change once, move, and press `.`:

```
diw   delete a word
n     jump to the next search match
.     delete that one too
```

**Exercise:** Delete the word `REMOVE`. Then search for the next one with
`/REMOVE` and `<Enter>`, and press `.`.

---> Delete both REMOVEs:

Please REMOVE this word and also REMOVE the other one.

---

## 2.9 Indenting — > and <

`>` and `<` shift lines by one indent level, with the same grammar as any
operator: `>>` for a line, `>i{` for everything inside braces, `<ap` for a
paragraph. (`=` re-indents by the language's own rules instead, so in a code
file `=i{` fixes indentation however broken it is.)

**Exercise:** The body of `main` is not indented. Get inside the braces and
press `>i{`.

---> Indent the body of main:

fn main() {
let x = 1;
let y = 2;
}

---

## Summary

```
Grammar:    [register] [count] OPERATOR [count] MOTION/TEXT-OBJECT

Operators:  d  y  c  >  <  =  g~  gU  gu
Doubles:    dd  yy  cc  >>  ==  (operator typed twice)

Text objs:  i/a  +  w W s p " ' ( { [ t

Count:      prefix to operator or motion; they multiply
Dot:        . repeats the last complete change
```

The key insight: learn `d`, `y`, `c`, then learn text objects separately.
Every combination works without memorising each one individually.

Continue with Lesson 3: Visual mode, registers, search, and macros.
