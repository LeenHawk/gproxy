# Read-only expressions

Configuration stores expressions as strings. Deserialization parses them once. Consumers validate names and result types against the current stage before using them. No assignment, scripts, calls, loops or I/O are available.

- Literals include double-quoted JSON strings, decimal numbers, booleans and null.
- Operators in increasing precedence are `||`, `&&`, equality, numeric comparisons, addition and subtraction, multiplication and division, then unary `!` and `-`. Parentheses override precedence.
- Names are dotted paths containing ASCII letters, digits and underscores. Each consumer provides its own field lookup. Values are scalars only.
- Predicates require true. Missing input is unknown, including under negation. A decisive boolean operand can still determine an AND or OR. Missing numeric inputs, division by zero and non-finite results return `None`.
- An expression is limited to 4096 bytes, 128 operands or nested expressions and 32 parser levels.
