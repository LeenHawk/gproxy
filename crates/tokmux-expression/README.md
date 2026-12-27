# Read-only expressions

Configuration stores expressions as strings. Deserialization parses them once. Consumers validate names and result types against the current stage before using them. No assignment, scripts, loops or I/O are available.

- Literals include double-quoted JSON strings, decimal numbers, booleans and null.
- Operators in increasing precedence are `||`, `&&`, equality, numeric comparisons, addition and subtraction, multiplication and division, then unary `!` and `-`. Parentheses override precedence.
- `text =~ "pattern"` binds like equality and searches a text for a regular expression, given in quotes. Start the pattern with `(?i)` to ignore case. A pattern that is too expensive for its input is unknown.
- `has(name)` is true if the field has a value, including null, a list or an object. `!has(name)` is true if it has none.
- Names are dotted paths containing ASCII letters, digits and underscores. Each consumer provides its own field lookup. Values are scalars. A list or an object only answers `has` and comparisons with null. A header sent several times matches `==` and `=~` with any of its values, and `!=` if all of them differ.
- Predicates require true. Missing input is unknown, including under negation. A decisive boolean operand can still determine an AND or OR. Missing numeric inputs, division by zero and non-finite results return `None`.
- An expression is limited to 4096 bytes, 128 operands or nested expressions and 32 parser levels.
