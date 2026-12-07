import type { ProviderPatchInput } from "$houdini/graphql/inputs";
const artifact = {
    "name": "IntegratedProviderUpdate",
    "kind": "HoudiniMutation",
    "hash": "031855ac215fc672501b2eb5c077fb5957b6160f9205b1743b7f79a1413dcbf9",
    "raw": `mutation IntegratedProviderUpdate($id: ID!, $input: ProviderPatchInput!) {
    integratedProviderUpdate(id: $id, input: $input) {
        node {
            id
            name
            catalog {
                baseUrl
                headerNames
                __typename
            }
            __typename
        }
        __typename
    }
}
`,

    "rootType": "Mutation",
    "stripVariables": [] as Array<string>,

    "selection": {
        "fields": {
            "integratedProviderUpdate": {
                "type": "IntegratedProviderPayload",
                "keyRaw": "integratedProviderUpdate(id: $id, input: $input)",

                "selection": {
                    "fields": {
                        "node": {
                            "type": "IntegratedProvider",
                            "keyRaw": "node",

                            "selection": {
                                "fields": {
                                    "id": {
                                        "type": "ID",
                                        "keyRaw": "id",
                                        "visible": true,
                                    },

                                    "name": {
                                        "type": "String",
                                        "keyRaw": "name",
                                        "visible": true,
                                    },

                                    "catalog": {
                                        "type": "IntegratedProviderCatalog",
                                        "keyRaw": "catalog",

                                        "selection": {
                                            "fields": {
                                                "baseUrl": {
                                                    "type": "String",
                                                    "keyRaw": "baseUrl",
                                                    "nullable": true,
                                                    "visible": true,
                                                },

                                                "headerNames": {
                                                    "type": "String",
                                                    "keyRaw": "headerNames",
                                                    "visible": true,
                                                },

                                                "__typename": {
                                                    "type": "String",
                                                    "keyRaw": "__typename",
                                                },
                                            },
                                        },

                                        "visible": true,
                                    },

                                    "__typename": {
                                        "type": "String",
                                        "keyRaw": "__typename",
                                    },
                                },
                            },

                            "visible": true,
                        },

                        "__typename": {
                            "type": "String",
                            "keyRaw": "__typename",
                        },
                    },
                },

                "visible": true,
            },
        },
    },

    "pluginData": {},

    "input": {
        "fields": {
            "id": "ID",
            "input": "ProviderPatchInput",
        },

        "types": {
            "ProviderBodyDefault": {
                "key": "String",
                "value": "String",
            },
            "ProviderCatalogRef": {
                "model": "String",
                "provider": "String",
            },
            "ProviderEffortMapping": {
                "high": "String",
                "low": "String",
                "max": "String",
                "medium": "String",
                "xhigh": "String",
            },
            "ProviderHeader": {
                "key": "String",
                "value": "String",
            },
            "ProviderHeaderUpdate": {
                "key": "String",
                "value": "String",
            },
            "ProviderModelConfiguration": {
                "bodyDefaults": "ProviderBodyDefault",
                "cachedPrice": "String",
                "cachedPriceEnabled": "Boolean",
                "capabilities": "ProviderModelCapability",
                "catalogRef": "ProviderCatalogRef",
                "contextLimitEnabled": "Boolean",
                "effortMapping": "ProviderEffortMapping",
                "enabled": "Boolean",
                "headers": "ProviderHeader",
                "inputPrice": "String",
                "inputPriceEnabled": "Boolean",
                "maxContextTokens": "ContextTokens",
                "maxInputTokens": "ContextTokens",
                "maxOutputTokens": "ContextTokens",
                "name": "String",
                "outputPrice": "String",
                "outputPriceEnabled": "Boolean",
                "path": "String",
                "protocol": "TextModelProtocol",
            },
            "ProviderModelWrite": {
                "configuration": "ProviderModelConfiguration",
                "id": "ID",
            },
            "ProviderPatchInput": {
                "apiKey": "String",
                "baseUrl": "String",
                "headers": "ProviderHeaderUpdate",
                "models": "ProviderModelWrite",
                "name": "String",
            },
        },

        "defaults": {},

        "runtimeScalars": {},
    },

} as const

export default artifact

export type IntegratedProviderUpdate = {
	readonly "input": IntegratedProviderUpdate$input;
	readonly "result": IntegratedProviderUpdate$result;
};

export type IntegratedProviderUpdate$result = {
	readonly integratedProviderUpdate: {
		readonly node: {
			readonly id: string;
			readonly name: string;
			readonly catalog: {
				readonly baseUrl: string | null;
				readonly headerNames: (string)[];
			};
		};
	};
};

export type IntegratedProviderUpdate$input = {
	id: string;
	input: ProviderPatchInput;
};

export type IntegratedProviderUpdate$optimistic = {
	readonly integratedProviderUpdate?: {
		readonly node?: {
			readonly id?: string;
			readonly name?: string;
			readonly catalog?: {
				readonly baseUrl?: string | null;
				readonly headerNames?: (string)[];
			};
		};
	};
};

export type IntegratedProviderUpdate$unmasked = {
	readonly integratedProviderUpdate: {
		readonly node: {
			readonly id: string;
			readonly name: string;
			readonly catalog: {
				readonly baseUrl: string | null;
				readonly headerNames: (string)[];
				readonly __typename: "IntegratedProviderCatalog";
			};
			readonly __typename: "IntegratedProvider";
		};
		readonly __typename: "IntegratedProviderPayload";
	};
};

export type IntegratedProviderUpdate$artifact = typeof artifact

"HoudiniHash=031855ac215fc672501b2eb5c077fb5957b6160f9205b1743b7f79a1413dcbf9"
