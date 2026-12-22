// SPDX-License-Identifier: AGPL-3.0
pragma solidity ^0.8.20;

import {IZiskVerifier} from "./IZiskVerifier.sol";
import {PilfflonkVerifier} from "./PilfflonkVerifier.sol";

/// @title Zisk Verifier
/// @author SilentSig
/// @notice This contracts implements a solidity verifier for Zisk.
contract ZiskVerifier is PilfflonkVerifier, IZiskVerifier {
    error InvalidProof();

    function VERSION() external pure returns (string memory) {
        return "v1.5.0-alpha";
    }

    /// @notice Root constant as bytes32 (pre-packed to match the original uint64[4] layout)
    /// @dev The root for a *leaf* proof. An aggregated proof is wrapped under its
    /// recurser's own verkey instead, so a caller verifying folds passes that one.
    /// Either way the value must be a constant of the calling contract -- see
    /// IZiskVerifier.
    function getRootCVadcopFinal() external pure returns (bytes32) {
        return bytes32(
            abi.encodePacked(
                uint64(4262358767655420767),
                uint64(11572023801648816993),
                uint64(17196391648695284234),
                uint64(16719313202497610070)));
    }

    /// @dev The order of BLS12-381's scalar field, which the final circuit reduces the digest to.
    uint256 internal constant _RFIELD =
        52435875175126190479447740508185965837690552500527637822603658699938581184513;

    /// @notice Hashes the public values into a field element of BLS12-381's scalar field.
    function hashPublicValues(
        bytes32 programVK,
        bytes32 rootCVadcopFinal,
        bytes calldata publicValues
    ) public pure returns (uint256) {
        return uint256(
            sha256(abi.encodePacked(programVK, publicValues, rootCVadcopFinal))
        ) % _RFIELD;
    }

    /// @notice Verifies a proof with given public values and vkey.
    function verifySnarkProof(
        bytes32 programVK,
        bytes32 rootCVadcopFinal,
        bytes calldata publicValues,
        bytes calldata proofBytes
    ) external view {
        uint256 publicValuesDigest = hashPublicValues(programVK, rootCVadcopFinal, publicValues);

        if (proofBytes.length != 7360) {
            revert InvalidProof();
        }
        bytes32[230] memory proofDecoded = abi.decode(proofBytes, (bytes32[230]));

        bool success = this.verifyProof(proofDecoded, [publicValuesDigest]);

        if (!success) {
            revert InvalidProof();
        }
    }
}
