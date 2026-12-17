;; A component that imports an instance exporting a record type, aliases that type into its own
;; type space, and imports a function that takes the aliased record.
(component
  (import "store" (instance $store
    (type $entry (record (field "key" string) (field "count" u32)))
    (export "entry" (type (eq $entry)))
  ))
  (alias export $store "entry" (type $e))
  (import "log" (func (param "entry" $e)))
)
