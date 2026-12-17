;; Like type_alias.wat, but the aliased record holds a list, which refers to another type. This
;; layer refuses that alias by name rather than renumber the component's type space.
(component
  (import "store" (instance $store
    (type $entry (record (field "data" (list u8))))
    (export "entry" (type (eq $entry)))
  ))
  (alias export $store "entry" (type $e))
  (import "log" (func (param "entry" $e)))
)
