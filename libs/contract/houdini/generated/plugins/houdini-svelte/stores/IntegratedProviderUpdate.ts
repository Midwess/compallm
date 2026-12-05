import artifact from '$houdini/artifacts/IntegratedProviderUpdate.js'
import type { IntegratedProviderUpdate$result, IntegratedProviderUpdate$input, IntegratedProviderUpdate$optimistic } from '$houdini/artifacts/IntegratedProviderUpdate.js'
import { MutationStore } from '$houdini/plugins/houdini-svelte/runtime/stores/mutation.js'

export class IntegratedProviderUpdateStore extends MutationStore<IntegratedProviderUpdate$result, IntegratedProviderUpdate$input, IntegratedProviderUpdate$optimistic> {
    constructor() {
        super({
            artifact,
        })
    }
}
