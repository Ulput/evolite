//! The training DAPI peer returns the same protobuf that getBlocks serves.
use dapi_grpc::Message;
use dapi_grpc::platform::v0::{
    GetBlocksRequest, GetBlocksResponse, get_blocks_request as req, get_blocks_response as resp,
};
use drive_proof_verifier::block_proof::fixtures::{CHAIN_ID, TestQuorum, block_answer};
use drive_proof_verifier::types::blocks::Blocks;

pub(super) fn answer(height: u64, signed: Vec<u8>, reply: evolite_api::TrainingReply) -> Vec<u8> {
    let mut block = block_answer(height, &[(signed, 0, Vec::new(), 10_000)]);
    if reply == evolite_api::TrainingReply::InvalidProof
        && let Some(signature) = block.proof.as_mut().and_then(|p| p.signature.first_mut())
    {
        *signature ^= 1;
    }
    GetBlocksResponse {
        version: Some(resp::Version::V0(resp::GetBlocksResponseV0 {
            blocks: vec![block],
        })),
    }
    .encode_to_vec()
}

#[derive(Debug)]
pub(super) struct Receipt {
    pub fee: u64,
    pub time_ms: u64,
    pub core_height: u32,
}

pub(super) fn verify(height: u64, expected: &[u8; 32], bytes: &[u8]) -> Result<Receipt, String> {
    let request = GetBlocksRequest {
        version: Some(req::Version::V0(req::GetBlocksRequestV0 {
            start_height: height,
            count: 1,
            prove: true,
        })),
    };
    let response = GetBlocksResponse::decode(bytes).map_err(|e| e.to_string())?;
    // This trust anchor lives in the isolated training client and is independent of the wire.
    let verified = Blocks::from_proved_response(&request, &response, &TestQuorum::new())
        .map_err(|e| e.to_string())?;
    let Some(resp::Version::V0(data)) = &response.version else {
        return Err("training response missing".into());
    };
    let correct_chain = data
        .blocks
        .first()
        .and_then(|block| block.proof.as_ref())
        .and_then(|proof| proof.header.as_ref())
        .is_some_and(|header| header.chain_id == CHAIN_ID);
    if !correct_chain {
        return Err("unexpected training chain".into());
    }
    let block = verified.0.first().ok_or("training block missing")?;
    let executed = block
        .transactions
        .iter()
        .find(|tx| &tx.hash == expected)
        .ok_or("signed transition absent from the proved block")?;
    if !executed.executed() {
        return Err(format!("proved execution error {}", executed.code));
    }
    Ok(Receipt {
        fee: u64::try_from(executed.gas_used).map_err(|e| e.to_string())?,
        time_ms: block.time_ms,
        core_height: block.core_chain_locked_height,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use dpp::serialization::PlatformSerializable;
    use dpp::state_transition::StateTransition;
    use dpp::state_transition::identity_credit_transfer_transition::{
        IdentityCreditTransferTransition, v0::IdentityCreditTransferTransitionV0,
    };
    use resp::get_blocks_response_v0::Block;

    fn changed(bytes: &[u8], change: impl FnOnce(&mut Block)) -> Vec<u8> {
        let mut response = GetBlocksResponse::decode(bytes).unwrap();
        let Some(resp::Version::V0(data)) = &mut response.version else {
            panic!("missing response");
        };
        change(&mut data.blocks[0]);
        response.encode_to_vec()
    }

    #[test]
    fn credit_demo_verifies_block_contents_metadata_quorum_and_execution() {
        let tx = StateTransition::IdentityCreditTransfer(IdentityCreditTransferTransition::V0(
            IdentityCreditTransferTransitionV0::default(),
        ));
        let hash = tx.transaction_id().unwrap();
        let bytes = answer(
            4,
            tx.serialize_to_bytes().unwrap(),
            evolite_api::TrainingReply::Delivered,
        );
        assert_eq!(verify(4, &hash, &bytes).unwrap().fee, 10_000);
        assert!(verify(4, &[0; 32], &bytes).is_err());
        assert!(verify(5, &hash, &bytes).is_err());
        for corrupt in [
            changed(&bytes, |b| b.time_ms += 1),
            changed(&bytes, |b| b.transactions[0].gas_used += 1),
            changed(&bytes, |b| b.transactions[0].state_transition[0] ^= 1),
            changed(&bytes, |b| b.proof.as_mut().unwrap().signature[0] ^= 1),
            changed(&bytes, |b| b.proof.as_mut().unwrap().quorum_hash[0] ^= 1),
            changed(&bytes, |b| b.proof = None),
        ] {
            assert!(verify(4, &hash, &corrupt).is_err());
        }
        let refused = changed(&bytes, |b| {
            *b = block_answer(4, &[(tx.serialize_to_bytes().unwrap(), 1, Vec::new(), 0)]);
        });
        assert!(
            verify(4, &hash, &refused)
                .unwrap_err()
                .contains("execution error")
        );
    }
}
