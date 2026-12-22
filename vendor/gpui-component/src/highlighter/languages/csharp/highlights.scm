[
  (real_literal)
  (integer_literal)
] @number
[
  (character_literal)
  (string_literal)
  (raw_string_literal)
  (verbatim_string_literal)
  (interpolated_string_expression)
  (interpolation_start)
  (interpolation_quote)
 ] @string
(escape_sequence) @string.escape
[
  (boolean_literal)
  (null_literal)
] @constant.builtin
(comment) @comment
[
  (modifier)
  "this"
  (implicit_type)
] @keyword
[
  "add"
  "alias"
  "as"
  "base"
  "break"
  "case"
  "catch"
  "checked"
  "class"
  "continue"
  "default"
  "delegate"
  "do"
  "else"
  "enum"
  "event"
  "explicit"
  "extern"
  "finally"
  "for"
  "foreach"
  "global"
  "goto"
  "if"
  "implicit"
  "interface"
  "is"
  "lock"
  "namespace"
  "notnull"
  "operator"
  "params"
  "return"
  "remove"
  "sizeof"
  "stackalloc"
  "static"
  "struct"
  "switch"
  "throw"
  "try"
  "typeof"
  "unchecked"
  "using"
  "while"
  "new"
  "await"
  "in"
  "yield"
  "get"
  "set"
  "when"
  "out"
  "ref"
  "from"
  "where"
  "select"
  "record"
  "init"
  "with"
  "let"
  "join"
  "on"
  "equals"
  "into"
  "orderby"
  "ascending"
  "descending"
  "group"
  "by"
  "and"
  "or"
  "not"
  "#if"
  "#elif"
  "#else"
  "#endif"
  "#region"
  "#endregion"
  "#nullable"
  "#pragma"
] @keyword
(interpolation) @embedded
(predefined_type) @type.builtin
(class_declaration name: (identifier) @type)
(struct_declaration name: (identifier) @type)
(enum_declaration name: (identifier) @type)
(record_declaration name: (identifier) @type)
(interface_declaration name: (identifier) @type.interface)
(generic_name (identifier) @type)
(object_creation_expression type: (identifier) @type)
(variable_declaration type: (identifier) @type)
(parameter type: (identifier) @type)
(property_declaration type: (identifier) @type)
(method_declaration returns: (identifier) @type)
(local_function_statement type: (identifier) @type)
(delegate_declaration type: (identifier) @type)
(delegate_declaration name: (identifier) @type)
(base_list (identifier) @type)
(type_argument_list (identifier) @type)
(type_parameter name: (identifier) @type)
(nullable_type type: (identifier) @type)
(array_type type: (identifier) @type)
(cast_expression type: (identifier) @type)
(typeof_expression type: (identifier) @type)
(is_expression right: (identifier) @type)
(as_expression right: (identifier) @type)
(catch_declaration type: (identifier) @type)
(foreach_statement type: (identifier) @type)
(declaration_expression type: (identifier) @type)
(declaration_pattern type: (identifier) @type)
(enum_member_declaration name: (identifier) @constant)
(member_access_expression name: (identifier) @property)
(member_binding_expression name: (identifier) @property)
(property_declaration name: (identifier) @property)
(constructor_declaration name: (identifier) @constructor)
(method_declaration name: (identifier) @function)
(local_function_statement name: (identifier) @function)
(attribute name: (identifier) @attribute)
(invocation_expression function: (identifier) @function)
(invocation_expression function: (generic_name (identifier) @function))
(invocation_expression function: (member_access_expression name: (identifier) @function))
(invocation_expression function: (member_access_expression name: (generic_name (identifier) @function)))
