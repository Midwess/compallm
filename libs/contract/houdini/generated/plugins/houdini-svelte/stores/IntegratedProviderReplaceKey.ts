import artifact from '$houdini/artifacts/IntegratedProviderReplaceKey.js'
import type { IntegratedProviderReplaceKey$result, IntegratedProviderReplaceKey$input, IntegratedProviderReplaceKey$optimistic } from '$houdini/artifacts/IntegratedProviderReplaceKey.js'
import { MutationStore } from '$houdini/plugins/houdini-svelte/runtime/stores/mutation.js'

export class IntegratedProviderReplaceKeyStore extends MutationStore<IntegratedProviderReplaceKey$result, IntegratedProviderReplaceKey$input, IntegratedProviderReplaceKey$optimistic> {
    constructor() {
        super({
            artifact,
        })
    }
}
