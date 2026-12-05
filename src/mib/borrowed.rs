use std::collections::BTreeSet;

use crate::error::{InterpretationError, LookupError};
use crate::mib::{SMIInterpretation, SMIScalar, SMITable, TableIndexValue, MIB};
use crate::parser::asn_type::Type;
use crate::types::{IdentifiedObj, Identifier, IntoOidExpr};

/// A descriptor whose MIB metadata is borrowed rather than copied.
#[derive(Debug)]
pub struct BorrowedObjectDescriptor<'m> {
    /// The canonical name and numeric OID of the described object.
    pub object: IdentifiedObj,
    /// The declared ASN.1 type, if any.
    pub declared_type: Option<&'m Type<Identifier>>,
    /// The object's SMI interpretation.
    pub smi_interpretation: Result<BorrowedInterpretation<'m>, &'m InterpretationError>,
}

/// An SMI interpretation borrowing its metadata from a MIB.
#[derive(Debug)]
pub enum BorrowedInterpretation<'m> {
    /// A namespace and its immediate children.
    Namespace(&'m BTreeSet<IdentifiedObj>),
    /// A scalar value.
    Scalar(&'m SMIScalar),
    /// A table.
    Table(&'m SMITable),
    /// A table row.
    TableRow(&'m SMITable),
    /// A table column or a particular cell.
    TableCell(BorrowedTableCell<'m>),
}

/// A table cell with borrowed schema and decoded instance indices.
#[derive(Debug)]
pub struct BorrowedTableCell<'m> {
    /// The scalar interpretation of the column.
    pub cell_interpretation: &'m SMIScalar,
    /// The table containing the column.
    pub table: &'m SMITable,
    /// The decoded indices present in the requested OID.
    pub instance_indices: Vec<(IdentifiedObj, TableIndexValue)>,
}

impl MIB {
    /// Describe an object while borrowing its type and interpretation metadata from this MIB.
    ///
    /// The canonical object identifier and decoded table indices are owned by the result.
    pub fn describe_object_borrowed(
        &self,
        expr: impl IntoOidExpr,
    ) -> Result<BorrowedObjectDescriptor<'_>, LookupError> {
        let num_oid = self.lookup_numeric_oid(expr)?;
        let (parent_num_oid, best_expr) = self.lookup_best_oidexpr_internal(&num_oid)?;
        let internal = self
            .oid_descriptor_tree
            .get(&parent_num_oid)
            .expect("lookup_best_oidexpr_internal guarantees a descriptor");

        let interpretation = match &internal.smi_interpretation {
            Ok(SMIInterpretation::Scalar(scalar)) => {
                let parent_oid = parent_num_oid.parent();
                let parent = self
                    .oid_descriptor_tree
                    .prefix_iter(&parent_oid)
                    .last()
                    .and_then(|node| node.value());
                match parent.map(|descriptor| &descriptor.smi_interpretation) {
                    Some(Ok(SMIInterpretation::TableRow(table))) => {
                        let indices = self.decode_table_cell_indices(
                            best_expr.fragment().iter().copied(),
                            table,
                        )?;
                        Ok(BorrowedInterpretation::TableCell(BorrowedTableCell {
                            cell_interpretation: scalar,
                            table,
                            instance_indices: indices,
                        }))
                    }
                    _ => Ok(BorrowedInterpretation::Scalar(scalar)),
                }
            }
            Ok(SMIInterpretation::Namespace(children)) => {
                Ok(BorrowedInterpretation::Namespace(children))
            }
            Ok(SMIInterpretation::Table(table)) => Ok(BorrowedInterpretation::Table(table)),
            Ok(SMIInterpretation::TableRow(table)) => Ok(BorrowedInterpretation::TableRow(table)),
            Ok(SMIInterpretation::TableCell(cell)) => {
                Ok(BorrowedInterpretation::TableCell(BorrowedTableCell {
                    cell_interpretation: &cell.cell_interpretation,
                    table: &cell.table,
                    instance_indices: cell.instance_indices.clone(),
                }))
            }
            Err(error) => Err(error),
        };

        Ok(BorrowedObjectDescriptor {
            object: IdentifiedObj::new(parent_num_oid, internal.name.clone()),
            declared_type: internal.declared_type.as_ref(),
            smi_interpretation: interpretation,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mib::linker::InternalObjectDescriptor;
    use crate::mib::{TableIndexEncoding, TableIndexValue};
    use crate::types::NumericOid;
    use sequence_trie::SequenceTrie;
    use std::collections::BTreeMap;

    fn fixture() -> MIB {
        let root = Identifier::root();
        let column = IdentifiedObj::new(NumericOid::new([1, 1, 1]), Identifier::new("T", "column"));
        let table = SMITable {
            table_object: IdentifiedObj::new(NumericOid::new([1]), Identifier::new("T", "table")),
            entry_object: IdentifiedObj::new(NumericOid::new([1, 1]), Identifier::new("T", "row")),
            entry_type_name: Identifier::new("T", "Entry"),
            field_interpretation: std::iter::once((
                column.clone(),
                SMIInterpretation::Scalar(SMIScalar::Integer(None)),
            ))
            .collect(),
            index_fields: vec![(column.clone(), TableIndexEncoding::Normal)],
        };
        let mut tree = SequenceTrie::new();
        tree.insert(
            &NumericOid::new(std::iter::empty::<u32>()),
            InternalObjectDescriptor {
                name: root.clone(),
                declared_type: None,
                smi_interpretation: Ok(SMIInterpretation::Namespace(BTreeSet::new())),
            },
        );
        tree.insert(
            &NumericOid::new([1, 1]),
            InternalObjectDescriptor {
                name: Identifier::new("T", "row"),
                declared_type: None,
                smi_interpretation: Ok(SMIInterpretation::TableRow(table)),
            },
        );
        tree.insert(
            &NumericOid::new([1, 1, 1]),
            InternalObjectDescriptor {
                name: column.identifier().clone(),
                declared_type: None,
                smi_interpretation: Ok(SMIInterpretation::Scalar(SMIScalar::Integer(None))),
            },
        );
        MIB {
            oid_descriptor_tree: tree,
            identifier_table: BTreeMap::from([(
                root,
                Ok(NumericOid::new(std::iter::empty::<u32>())),
            )]),
        }
    }

    #[test]
    fn borrows_table_and_decodes_distinct_instances() {
        let mib = fixture();
        let table = match &mib
            .oid_descriptor_tree
            .get(&[1, 1])
            .unwrap()
            .smi_interpretation
        {
            Ok(SMIInterpretation::TableRow(table)) => table,
            other => panic!("unexpected row: {:?}", other),
        };
        for value in [7, 9] {
            let oid = [1, 1, 1, value];
            let obj = mib.describe_object_borrowed(NumericOid::new(oid)).unwrap();
            let original = mib.describe_object(NumericOid::new(oid)).unwrap();
            assert_eq!(obj.object, original.object);
            match (&obj.smi_interpretation, original.smi_interpretation) {
                (
                    Ok(BorrowedInterpretation::TableCell(cell)),
                    Ok(SMIInterpretation::TableCell(owned)),
                ) => {
                    assert!(std::ptr::eq(cell.table, table));
                    assert_eq!(cell.instance_indices, owned.instance_indices);
                    assert_eq!(
                        cell.instance_indices[0].1,
                        TableIndexValue::Integer(value.into())
                    );
                }
                other => panic!("unexpected interpretations: {:?}", other),
            }
        }
    }

    #[test]
    fn namespace_and_scalar_match_owned_descriptions() {
        let mut mib = fixture();
        mib.oid_descriptor_tree.insert(
            &NumericOid::new([2]),
            InternalObjectDescriptor {
                name: Identifier::new("T", "scalar"),
                declared_type: None,
                smi_interpretation: Ok(SMIInterpretation::Scalar(SMIScalar::Text)),
            },
        );
        mib.identifier_table
            .insert(Identifier::new("T", "scalar"), Ok(NumericOid::new([2])));
        for oid in [&[][..], &[2, 0][..], &[999][..]] {
            let owned = mib.describe_object(NumericOid::new(oid)).unwrap();
            let borrowed = mib.describe_object_borrowed(NumericOid::new(oid)).unwrap();
            assert_eq!(borrowed.object, owned.object);
            match (&borrowed.smi_interpretation, &owned.smi_interpretation) {
                (Ok(BorrowedInterpretation::Namespace(a)), Ok(SMIInterpretation::Namespace(b))) => {
                    assert_eq!(*a, b);
                }
                (Ok(BorrowedInterpretation::Scalar(a)), Ok(SMIInterpretation::Scalar(b))) => {
                    assert_eq!(*a, b);
                }
                other => panic!("unexpected interpretations: {:?}", other),
            }
        }
        let name = Identifier::new("T", "scalar");
        assert_eq!(
            mib.describe_object_borrowed(&name).unwrap().object,
            mib.describe_object(&name).unwrap().object
        );
    }

    #[test]
    fn failed_lookup_matches_owned_lookup() {
        let mut mib = fixture();
        mib.identifier_table.remove(&Identifier::root());
        let oid = [1, 1, 1, 7];
        let expected = mib.describe_object(NumericOid::new(oid)).unwrap_err();
        assert_eq!(
            mib.describe_object_borrowed(NumericOid::new(oid))
                .unwrap_err()
                .to_string(),
            expected.to_string()
        );
    }

    #[test]
    fn failed_index_decoding_matches_owned_lookup() {
        let mut mib = fixture();
        let row = mib.oid_descriptor_tree.get_mut(&[1, 1]).unwrap();
        let Ok(SMIInterpretation::TableRow(table)) = &mut row.smi_interpretation else {
            panic!("expected a table row");
        };
        let index = table.index_fields[0].0.clone();
        table
            .field_interpretation
            .insert(index, SMIInterpretation::Scalar(SMIScalar::Bytes));
        let oid = [1, 1, 1, 3, 10];
        let expected = mib.describe_object(NumericOid::new(oid)).unwrap_err();
        assert_eq!(
            mib.describe_object_borrowed(NumericOid::new(oid))
                .unwrap_err()
                .to_string(),
            expected.to_string()
        );
    }
}
